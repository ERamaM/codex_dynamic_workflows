//! Prevent Windows descendants from keeping the CLI caller's captured pipes open.
pub(crate) fn prepare() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsHandle, AsRawHandle};
        use win_handles_sys::{HandleFlags, set_handle_information};
        let (input, output, errors) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
        for handle in [input.as_handle(), output.as_handle(), errors.as_handle()] {
            let raw = handle.as_raw_handle();
            // A detached process may have no standard stream. Borrowed std handles
            // stay usable here; changing inheritance does not close or replace them.
            if !raw.is_null() && raw as isize != -1 {
                set_handle_information(handle, HandleFlags::INHERIT, HandleFlags::NONE)
                    .map_err(|error| format!("cannot isolate standard handles: {error}"))?;
            }
        }
    }
    Ok(())
}
