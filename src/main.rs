//! Lumenix: one app to control all your displays.
//!
//! This is a placeholder entry point. The real app (Slint UI, monitor
//! backends, tray) is built milestone by milestone; see the project plan.

fn main() {
    println!("{}", banner());
}

fn banner() -> String {
    format!("Lumenix {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_contains_name_and_version() {
        let b = banner();
        assert!(b.starts_with("Lumenix "));
        assert!(b.ends_with(env!("CARGO_PKG_VERSION")));
    }
}
