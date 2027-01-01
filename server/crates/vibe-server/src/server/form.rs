use std::collections::HashMap;
use std::num::NonZeroUsize;

pub(super) struct FormValues<'a> {
    values: &'a HashMap<String, String>,
}

impl<'a> FormValues<'a> {
    pub fn new(values: &'a HashMap<String, String>) -> Self {
        Self { values }
    }

    pub fn bool(&self, name: &str) -> bool {
        matches!(
            self.values.get(name).map(String::as_str),
            Some("1" | "t" | "T" | "true" | "TRUE" | "True" | "yes" | "on")
        )
    }

    pub fn i32(&self, name: &str) -> i32 {
        self.values.get(name).and_then(|value| value.parse().ok()).unwrap_or(0)
    }

    pub fn f32(&self, name: &str) -> f32 {
        self.values.get(name).and_then(|value| value.parse().ok()).unwrap_or(0.0)
    }

    /// A count of at least 1; `None` when the field is absent or empty. Anything else is an
    /// error, where the other numbers read as unset: a limit that is silently dropped looks
    /// like one that was applied.
    pub fn count(&self, name: &str) -> Result<Option<NonZeroUsize>, String> {
        self.values
            .get(name)
            .filter(|value| !value.is_empty())
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| format!("'{name}' must be a whole number of at least 1"))
            })
            .transpose()
    }

    pub fn string(&self, name: &str) -> Option<String> {
        self.values.get(name).filter(|value| !value.is_empty()).cloned()
    }

    pub fn str_or<'b>(&'b self, name: &str, default: &'b str) -> &'b str {
        self.values.get(name).map(String::as_str).unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(value: Option<&str>) -> Result<Option<usize>, String> {
        let form = value
            .map(|value| ("max_speakers".to_string(), value.to_string()))
            .into_iter()
            .collect();
        let count = FormValues::new(&form).count("max_speakers")?;
        Ok(count.map(NonZeroUsize::get))
    }

    #[test]
    fn a_count_is_optional_and_at_least_one() {
        assert_eq!(count(None), Ok(None));
        assert_eq!(count(Some("")), Ok(None));
        assert_eq!(count(Some("1")), Ok(Some(1)));
        assert_eq!(count(Some("12")), Ok(Some(12)));
        for value in ["0", "-1", "2.5", "two", "99999999999999999999999"] {
            let message = count(Some(value)).unwrap_err();
            assert!(message.contains("'max_speakers'"), "{value}: {message}");
        }
    }
}
