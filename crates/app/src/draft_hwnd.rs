#[cfg(windows)]
include!("application.rs");

#[cfg(windows)]
fn main() -> Result<()> {
    draft_assist::probe()
}

#[cfg(not(windows))]
fn main() {}
