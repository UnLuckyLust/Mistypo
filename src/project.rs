//! Canonical project identity used by repository links and release checks.

pub(crate) const GITHUB_REPO: &str = "UnLuckyLust/mistypo";
pub(crate) const GITHUB_URL: &str = "https://github.com/UnLuckyLust/mistypo";

#[cfg(all(test, mistypo_local_tests))]
mod tests {
  include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests-local/project.rs"
  ));
}
