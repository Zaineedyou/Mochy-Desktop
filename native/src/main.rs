// the desktop program; everything lives in the library so the android build can start the same app from android_main

// a release build on windows opens no console window behind the app
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    // the youtube sign-in window runs in this same binary as a child process (see login.rs)
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let mut args = std::env::args_os().skip(1);
        if let (Some(flag), Some(dir)) = (args.next(), args.next()) {
            if flag == mochy_native::LOGIN_FLAG {
                mochy_native::login_child(dir.into());
                return;
            }
        }
    }
    mochy_native::run();
}
