//! Limits FEAGI to the processor cores named in `system.cpu_cores`
//!
//! It has to happen before the first thread is started: on Linux a thread gets the cores of the thread that
//! starts it, so the engine, the REST API and Zenoh all stay on these.

use crate::error::FeagiError;

/// Keeps FEAGI on `cores`, counted from 0. An empty list changes nothing
pub fn limit_to(cores: &[usize]) -> Result<(), FeagiError> {
    if cores.is_empty() {
        return Ok(());
    }
    platform::limit_to(cores)
}

#[cfg(any(target_os = "linux", windows, test))]
fn invalid(reason: String) -> FeagiError {
    FeagiError::SettingInvalid {
        setting: "system.cpu_cores",
        reason,
    }
}

/// Every one of `cores` has to be one of `allowed`, which is in rising order. A system may take a list with
/// some cores it cannot use and leave them out without saying so, so this is checked first
#[cfg(any(target_os = "linux", windows, test))]
fn check(cores: &[usize], allowed: &[usize]) -> Result<(), FeagiError> {
    match cores.iter().find(|core| !allowed.contains(core)) {
        Some(core) => Err(invalid(format!(
            "FEAGI cannot use core {core} on this computer. It can use cores {}",
            ranges(allowed)
        ))),
        None => Ok(()),
    }
}

/// `0-3, 6` for 0, 1, 2, 3 and 6
#[cfg(any(target_os = "linux", windows, test))]
fn ranges(cores: &[usize]) -> String {
    cores
        .chunk_by(|first, next| first + 1 == *next)
        .map(|run| match run {
            [only] => only.to_string(),
            [first, .., last] => format!("{first}-{last}"),
            [] => String::new(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{check, invalid, FeagiError};
    use std::io::Error;

    const SET_SIZE: usize = libc::CPU_SETSIZE as usize;

    pub fn limit_to(cores: &[usize]) -> Result<(), FeagiError> {
        check(cores, &allowed()?)?;
        let mut set = empty_set();
        for &core in cores {
            // SAFETY: `check` passed, so `core` is below `SET_SIZE`
            unsafe { libc::CPU_SET(core, &mut set) };
        }
        // SAFETY: the set is initialised and its size is the one given. 0 is this thread
        match unsafe { libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &set) } {
            0 => Ok(()),
            _ => Err(invalid(Error::last_os_error().to_string())),
        }
    }

    /// The cores this thread may use now, which `taskset` or a container may already have limited
    pub fn allowed() -> Result<Vec<usize>, FeagiError> {
        let mut set = empty_set();
        // SAFETY: the set is writable and its size is the one given. 0 is this thread
        if unsafe { libc::sched_getaffinity(0, size_of::<libc::cpu_set_t>(), &mut set) } != 0 {
            return Err(invalid(Error::last_os_error().to_string()));
        }
        Ok((0..SET_SIZE)
            // SAFETY: `core` is below `SET_SIZE`
            .filter(|&core| unsafe { libc::CPU_ISSET(core, &set) })
            .collect())
    }

    fn empty_set() -> libc::cpu_set_t {
        // SAFETY: a set is an array of integers, and all zeros is the empty set
        unsafe { std::mem::zeroed() }
    }
}

#[cfg(windows)]
mod platform {
    use super::{check, invalid, FeagiError};
    use std::io::Error;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessAffinityMask, SetProcessAffinityMask,
    };

    /// One mask holds this many cores
    const MASK_SIZE: usize = usize::BITS as usize;

    pub fn limit_to(cores: &[usize]) -> Result<(), FeagiError> {
        if cores.iter().any(|&core| core >= MASK_SIZE) {
            return Err(invalid("on Windows, choose cores from 0 to 63".to_string()));
        }
        check(cores, &allowed()?)?;
        let mask = cores.iter().fold(0_usize, |mask, &core| mask | (1 << core));
        // SAFETY: the handle of this process is always valid
        if unsafe { SetProcessAffinityMask(GetCurrentProcess(), mask) } == 0 {
            return Err(invalid(Error::last_os_error().to_string()));
        }
        size_engine_threads(mask.count_ones() as usize)
    }

    /// The cores this process may use now
    pub fn allowed() -> Result<Vec<usize>, FeagiError> {
        let (mut process, mut system) = (0_usize, 0_usize);
        // SAFETY: the handle of this process is always valid, and both masks are writable
        if unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } == 0 {
            return Err(invalid(Error::last_os_error().to_string()));
        }
        Ok((0..MASK_SIZE)
            .filter(|&core| process & (1 << core) != 0)
            .collect())
    }

    /// Windows does not tell Rust about the limit, so the engine would start a thread for every core of the
    /// computer. `RAYON_NUM_THREADS` still wins, as it does without a limit
    fn size_engine_threads(cores: usize) -> Result<(), FeagiError> {
        if std::env::var_os("RAYON_NUM_THREADS").is_some() {
            return Ok(());
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(cores)
            .build_global()
            .map_err(|error| invalid(error.to_string()))
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::FeagiError;

    pub fn limit_to(_cores: &[usize]) -> Result<(), FeagiError> {
        tracing::warn!("system.cpu_cores has no effect on macOS, so FEAGI uses all cores");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_that_cannot_be_used_is_named_with_those_that_can() {
        assert!(check(&[3, 0, 3], &[0, 1, 2, 3]).is_ok());
        let message = check(&[1, 9], &[0, 1, 2, 3, 6]).expect_err("no core 9");
        assert_eq!(
            message.to_string(),
            "system.cpu_cores is not valid: FEAGI cannot use core 9 on this computer. It can use cores 0-3, 6"
        );
    }

    #[test]
    fn no_cores_named_changes_nothing() {
        assert!(limit_to(&[]).is_ok());
    }

    /// In a process of its own, as the limit is for the whole process
    #[cfg(windows)]
    #[test]
    fn the_process_and_the_engine_stay_on_the_cores() {
        const NAME: &str = "cpu_cores::tests::the_process_and_the_engine_stay_on_the_cores";
        const CHILD: &str = "FEAGI_TEST_CPU_CORES_CHILD";

        if std::env::var_os(CHILD).is_some() {
            let core = platform::allowed().expect("the cores are known")[0];
            limit_to(&[core]).expect("a core that is allowed");
            assert_eq!(platform::allowed().expect("the cores are known"), [core]);
            assert_eq!(rayon::current_num_threads(), 1);
            assert!(limit_to(&[64]).is_err());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args([NAME, "--exact"])
            .env(CHILD, "1")
            .env_remove("RAYON_NUM_THREADS")
            .output()
            .expect("the test can be run again");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && text.contains("1 passed"),
            "{text}"
        );
    }

    /// On a thread of its own, so the other tests keep every core
    #[cfg(target_os = "linux")]
    #[test]
    fn threads_started_afterwards_stay_on_the_cores() {
        std::thread::spawn(|| {
            let core = platform::allowed().expect("the cores are known")[0];
            limit_to(&[core]).expect("a core that is allowed");
            let inherited = std::thread::spawn(platform::allowed)
                .join()
                .expect("the thread ends")
                .expect("the cores are known");
            assert_eq!(inherited, [core]);
            assert!(limit_to(&[libc::CPU_SETSIZE as usize]).is_err());
        })
        .join()
        .expect("the thread ends");
    }
}
