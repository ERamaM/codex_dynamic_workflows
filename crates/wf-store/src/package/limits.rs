pub(crate) const MAX_FILES: usize = 512;
pub(crate) const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_TRANSPORT_BYTES: usize = 48 * 1024 * 1024;
pub(crate) const MAX_ENCODED_FILE_BYTES: usize = 44_739_244;
pub(crate) const MAX_ENCODED_TOTAL_BYTES: usize = MAX_ENCODED_FILE_BYTES + 4 * MAX_FILES;
