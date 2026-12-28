//! The genome FEAGI starts with: a genome file of the new core, one of the old FEAGI, or none

use crate::error::FeagiError;
use feagi_core::connectome::quantization_levels::FeagiIndexQuantizationLegacy;
use feagi_core::genome::data::genomes::file::GENOME_FILE_MARKER;
use feagi_core::genome::data::genomes::storage::GenomeStorageLiteOrFull;
use std::path::Path;
use tracing::info;
#[cfg(feature = "legacy-genomes")]
use tracing::warn;

/// What the brain server starts from. The index size is the one of the brain server and of genome files
pub type Genome = GenomeStorageLiteOrFull<FeagiIndexQuantizationLegacy>;

const FILE_EXTENSION: &str = "genome";

/// Converted from `barebones_genome.json`, the barebones genome of the released FEAGI. In the program as a file of
/// the new core, so that a build that can't convert old genomes has it too
pub const BAREBONES_GENOME: &[u8] = include_bytes!("../genomes/barebones.genome");

/// Converted from `essential_genome.json`, the essential genome of the released FEAGI, in the same way
pub const ESSENTIAL_GENOME: &[u8] = include_bytes!("../genomes/essential.genome");

/// Reads a genome file. One without the marker of the new core is taken for a genome of the old FEAGI
pub fn open(path: &Path) -> Result<Genome, FeagiError> {
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(FILE_EXTENSION))
    {
        return Err(FeagiError::GenomeExtension(path.to_path_buf()));
    }
    let bytes = std::fs::read(path).map_err(|error| FeagiError::GenomeUnreadable {
        path: path.to_path_buf(),
        error,
    })?;
    if !bytes.starts_with(&GENOME_FILE_MARKER) {
        return convert(path, &bytes);
    }
    let genome = Genome::from_file_bytes(&bytes).map_err(|error| FeagiError::GenomeInvalid {
        path: path.to_path_buf(),
        error,
    })?;
    info!("Opened the genome {}", path.display());
    Ok(genome)
}

/// The barebones genome, for a FEAGI started without a genome: Power and Death, and nothing else
pub fn barebones() -> Genome {
    Genome::from_file_bytes(BAREBONES_GENOME).expect("the tests open the genome in the program")
}

/// Converts a genome of the old FEAGI and tells the user what could not be converted. The file stays as it is
#[cfg(feature = "legacy-genomes")]
fn convert(path: &Path, bytes: &[u8]) -> Result<Genome, FeagiError> {
    let migrated = feagi_core::migrator::migrate_genome(bytes).map_err(|error| {
        FeagiError::LegacyGenomeInvalid {
            path: path.to_path_buf(),
            error,
        }
    })?;
    let report = migrated.report;
    let counts = &report.counts;
    info!(
        "Converted the genome {} of the old FEAGI: {} of {} cortical areas, {} of {} connections",
        path.display(),
        counts.areas_converted,
        counts.areas_total,
        counts.connections_converted,
        counts.connections_total
    );
    for problem in &report.chain.blocking_errors {
        warn!("The old genome has a problem: {problem}");
    }
    for (reason, count) in &report.skipped_by_reason {
        warn!("Left out {count} areas or connections of the old genome: {reason}");
    }
    Ok(migrated.genome)
}

#[cfg(not(feature = "legacy-genomes"))]
fn convert(path: &Path, _bytes: &[u8]) -> Result<Genome, FeagiError> {
    Err(FeagiError::LegacyGenomeNotSupported(path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_barebones_genome_has_only_power_and_death() {
        let Genome::Lite(genome) = barebones() else {
            panic!("genome files hold no connectome")
        };
        let areas = genome.get_cortical_areas();
        let mut ids = areas.keys().map(|id| id.to_bytes()).collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, [*b"___death", *b"___power"]);
    }

    /// Fails when the core writes genome files in another way than when the file was made. The README says how to
    /// make it again
    #[cfg(feature = "legacy-genomes")]
    #[test]
    fn the_barebones_genome_is_the_one_of_the_released_feagi() {
        let old = include_bytes!("../genomes/barebones_genome.json");
        let migrated =
            feagi_core::migrator::migrate_genome(old).expect("the old genome can be converted");
        let bytes = migrated
            .genome
            .to_file_bytes()
            .expect("the genome can be saved");
        assert!(
            bytes == BAREBONES_GENOME,
            "genomes/barebones.genome is out of date"
        );
    }

    /// As the test above, for the genome that is loaded over REST
    #[cfg(feature = "legacy-genomes")]
    #[test]
    fn the_essential_genome_is_the_one_of_the_released_feagi() {
        let old = include_bytes!("../genomes/essential_genome.json");
        let migrated =
            feagi_core::migrator::migrate_genome(old).expect("the old genome can be converted");
        let bytes = migrated
            .genome
            .to_file_bytes()
            .expect("the genome can be saved");
        assert!(
            bytes == ESSENTIAL_GENOME,
            "genomes/essential.genome is out of date"
        );
    }
}
