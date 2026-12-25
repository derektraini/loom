//! A tiny flag parser: `--flag`, `--key value`, `--key=value`, and positionals.

pub struct Args {
    rest: Vec<String>,
}

impl Args {
    pub fn new(argv: Vec<String>) -> Self {
        Args { rest: argv }
    }

    /// Remove `--name` if present.
    pub fn flag(&mut self, name: &str) -> bool {
        match self.rest.iter().position(|a| a == name) {
            Some(i) => {
                self.rest.remove(i);
                true
            }
            None => false,
        }
    }

    /// Remove `--name value` / `--name=value` and return the value.
    pub fn opt(&mut self, name: &str) -> anyhow::Result<Option<String>> {
        let prefix = format!("{name}=");
        if let Some(i) = self.rest.iter().position(|a| a.starts_with(&prefix)) {
            return Ok(Some(self.rest.remove(i)[prefix.len()..].to_string()));
        }
        match self.rest.iter().position(|a| a == name) {
            Some(i) if i + 1 < self.rest.len() => {
                self.rest.remove(i);
                Ok(Some(self.rest.remove(i)))
            }
            Some(_) => anyhow::bail!("{name} needs a value"),
            None => Ok(None),
        }
    }

    /// What is left must be positionals; an unconsumed `--flag` is a usage error.
    pub fn positionals(self) -> anyhow::Result<Vec<String>> {
        if let Some(unknown) = self.rest.iter().find(|a| a.starts_with("--")) {
            anyhow::bail!("unknown option `{unknown}`");
        }
        Ok(self.rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Args {
        Args::new(list.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn flags_options_and_positionals() {
        let mut a = args(&["--model", "haiku", "--json", "--tools=", "say hi"]);
        assert!(a.flag("--json") && !a.flag("--json"));
        assert_eq!(a.opt("--model").unwrap().as_deref(), Some("haiku"));
        assert_eq!(a.opt("--tools").unwrap().as_deref(), Some(""));
        assert_eq!(a.opt("--effort").unwrap(), None);
        assert_eq!(a.positionals().unwrap(), vec!["say hi"]);
    }

    #[test]
    fn errors_are_reported() {
        args(&["--model"]).opt("--model").unwrap_err();
        args(&["--bogus", "x"]).positionals().unwrap_err();
    }
}
