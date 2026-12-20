//! The genome FEAGI starts with: a genome file of the new core, one of the old FEAGI, or none

use crate::error::FeagiError;
use feagi_connectome::connectome_basis::quantization_levels::FeagiIndexQuantizationLegacy;
use feagi_core::feagi_basis::target_frequency::TargetFrequency;
use feagi_genome::data::containers::GenomeObjectMetadata;
use feagi_genome::data::genomes::file::GENOME_FILE_MARKER;
use feagi_genome::data::genomes::genome_builder::{BrainRegionIDBuilder, GenomeBuilder};
use feagi_genome::data::genomes::storage::GenomeStorageLiteOrFull;
use std::path::Path;
use tracing::info;
#[cfg(feature = "legacy-genomes")]
use tracing::warn;

/// What the brain server starts from. The index size is the one of the brain server and of genome files
pub type Genome = GenomeStorageLiteOrFull<FeagiIndexQuantizationLegacy>;

const FILE_EXTENSION: &str = "genome";

/// The name of the one region of an empty brain, as in the old FEAGI
const ROOT_REGION_NAME: &str = "Root Brain Region";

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

/// A genome with nothing but the root region, for a FEAGI started without a genome
pub fn empty(burst_frequency: TargetFrequency) -> Genome {
    let root_region = GenomeObjectMetadata {
        name: ROOT_REGION_NAME.to_string(),
        description: String::new(),
    };
    let builder = GenomeBuilder::init_void(
        root_region,
        burst_frequency,
        BrainRegionIDBuilder::default(),
    );
    Genome::Lite(builder.export_as_storage_genome_lite())
}

/// Converts a genome of the old FEAGI and tells the user what could not be converted. The file stays as it is
#[cfg(feature = "legacy-genomes")]
fn convert(path: &Path, bytes: &[u8]) -> Result<Genome, FeagiError> {
    let migrated =
        feagi_migrator::migrate_genome(bytes).map_err(|error| FeagiError::LegacyGenomeInvalid {
            path: path.to_path_buf(),
            error,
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
