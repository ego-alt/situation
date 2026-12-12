//! Reading the command line: `situation <command> [--flag value]...`.

/// The value after `--name`, if it's given.
pub fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}
