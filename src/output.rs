//! A downstream reader can finish early. Propagate other write failures and
//! never treat a broken input file, network connection or CLI as a closed stdout.
use std::fmt;
use std::io::{self, Write};
use std::os::fd::AsFd;

pub(crate) fn write(args: fmt::Arguments<'_>, newline: bool) -> io::Result<bool> {
    // Stdout silently accepts an invalid descriptor on some platforms. A
    // safe duplicate lets us distinguish a closed consumer from EBADF.
    let guard = io::stdout().lock();
    let mut out = std::fs::File::from(guard.as_fd().try_clone_to_owned()?);
    let result = if newline {
        writeln!(out, "{args}")
    } else {
        out.write_fmt(args)
    };
    match result.and_then(|_| out.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

macro_rules! outln {
    ($($arg:tt)*) => {{ let _ = $crate::output::write(format_args!($($arg)*), true)?; }};
}

macro_rules! out_text {
    ($($arg:tt)*) => {{ let _ = $crate::output::write(format_args!($($arg)*), false)?; }};
}
