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

    /// Every occurrence of a repeatable option.
    pub fn opts(&mut self, name: &str) -> anyhow::Result<Vec<String>> {
        let mut all = Vec::new();
        while let Some(v) = self.opt(name)? {
            all.push(v);
        }
        Ok(all)
    }

    pub fn parsed<T: std::str::FromStr>(&mut self, name: &str) -> anyhow::Result<Option<T>> {
        match self.opt(name)? {
            Some(v) => v.parse::<T>().map(Some).map_err(|_| anyhow::anyhow!("{name}: cannot parse `{v}`")),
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
        let mut a = args(&["--model", "haiku", "--json", "--tools=", "--add-dir", "a", "say hi", "--add-dir=b", "--timeout", "7"]);
        assert!(a.flag("--json") && !a.flag("--json"));
        assert_eq!(a.opt("--model").unwrap().as_deref(), Some("haiku"));
        assert_eq!(a.opt("--tools").unwrap().as_deref(), Some(""));
        assert_eq!(a.opt("--effort").unwrap(), None);
        assert_eq!(a.opts("--add-dir").unwrap(), vec!["b", "a"]);
        assert_eq!(a.parsed::<u64>("--timeout").unwrap(), Some(7));
        assert_eq!(a.positionals().unwrap(), vec!["say hi"]);
    }

    #[test]
    fn errors_are_reported() {
        assert!(args(&["--model"]).opt("--model").is_err());
        assert!(args(&["--timeout", "soon"]).parsed::<u64>("--timeout").is_err());
        assert!(args(&["--bogus", "x"]).positionals().is_err());
    }
}
