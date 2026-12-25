#[cfg(target_os = "android")]
mod ui;

pub mod mailbox;

#[cfg(target_os = "android")]
mod bridge;
