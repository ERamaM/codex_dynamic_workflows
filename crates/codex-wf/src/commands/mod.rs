pub(crate) mod apply;
pub mod catalog;
pub mod channel_rules;
pub mod channels;
pub mod checkpoint;
mod clean;
mod doctor;
pub mod efficiency;
pub use clean::{CleanOptions, CleanReport, CleanSkip, clean_runs};
pub mod activity;
mod install;
mod resume;
mod run;
mod status;
mod uninstall;
pub use doctor::{
    DoctorCheck, DoctorReport, doctor, doctor_current, integration_inventory,
    integration_inventory_file,
};
pub use install::{InstallPaths, InstallReport, install, install_plugin};
pub use uninstall::{uninstall, uninstall_with_purge};
pub mod session;
pub mod team;
#[cfg(test)]
#[path = "../../tests/support/team_fixture.rs"]
mod team_fixture;
pub mod watch;
pub mod watcher;
pub use resume::{resume_warning, validate_resume};
pub use run::{
    launch_runner, launch_with_program, prepare_run, preview, preview_with_type_snapshots, run_id,
    show_preview,
};
pub(crate) use run::{preview_data, preview_with_references};
pub use status::{list_runs, select_run};

#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    encoded
}

pub(crate) mod ui;
