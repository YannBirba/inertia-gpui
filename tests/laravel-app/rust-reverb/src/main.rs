//! A Laravel for Rust application that only runs its console commands, for
//! `reverb:start`. The app id, key and secret come from `REVERB_APP_ID`,
//! `REVERB_APP_KEY` and `REVERB_APP_SECRET`.

use std::process::ExitCode;

fn main() -> ExitCode {
    laravel::Application::configure().run()
}
