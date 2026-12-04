//! Recompila cuando cambian las migraciones que `sqlx::migrate!` incrusta.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
