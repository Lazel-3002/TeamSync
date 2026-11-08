//! Localization templates: a legacy-dictionary key with `{0}`, `{1}`…
//! placeholders (`{0} olarak kararını ver` → `Make your decision as {0}`)
//! matches a whole Turkish text and keeps the values, so text composed on
//! another peer (in Turkish) is translated on the receiver's screen.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<String>,
    idx: Vec<usize>,
    target: String,
}

impl Template {
    /// None for a key without placeholders, a malformed one, or one with two
    /// placeholders in a row (their values cannot be told apart).
    pub fn parse(key: &str, target: &str) -> Option<Template> {
        let (mut parts, mut idx) = (Vec::new(), Vec::new());
        let mut rest = key;
        while let Some(open) = rest.find('{') {
            let close = rest[open..].find('}')? + open;
            let n: usize = rest[open + 1..close].parse().ok()?;
            parts.push(rest[..open].to_string());
            idx.push(n);
            rest = &rest[close + 1..];
        }
        parts.push(rest.to_string());
        if idx.is_empty() || parts[1..parts.len() - 1].iter().any(String::is_empty) {
            return None;
        }
        Some(Template { parts, idx, target: target.to_string() })
    }

    /// Characters outside placeholders: more specific templates are tried first.
    pub fn literal_len(&self) -> usize {
        self.parts.iter().map(|p| p.chars().count()).sum()
    }

    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// The placeholder values when `value` has this template's shape.
    pub fn capture(&self, value: &str) -> Option<Vec<String>> {
        let mut rest = value.strip_prefix(self.parts[0].as_str())?;
        let mut caps = Vec::with_capacity(self.idx.len());
        let n = self.parts.len();
        for (i, part) in self.parts[1..].iter().enumerate() {
            let cap = if i == n - 2 {
                let c = rest.strip_suffix(part.as_str())?;
                rest = "";
                c
            } else {
                let pos = rest.find(part.as_str())?;
                let c = &rest[..pos];
                rest = &rest[pos + part.len()..];
                c
            };
            if cap.trim().is_empty() {
                return None;
            }
            caps.push(cap.to_string());
        }
        Some(caps)
    }

    /// Matches `value` and fills the target, each captured value passed
    /// through `part` (e.g. a role name lookup). The target may reorder
    /// placeholders.
    pub fn apply(&self, value: &str, part: impl Fn(&str) -> String) -> Option<String> {
        let caps = self.capture(value)?;
        let mut out = self.target.clone();
        for (i, c) in caps.iter().enumerate() {
            out = out.replace(&format!("{{{}}}", self.idx[i]), &part(c));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(s: &str) -> String {
        match s {
            "Vampir" => "Vampire".into(),
            "Büyücü" => "Seer".into(),
            other => other.into(),
        }
    }

    #[test]
    fn leading_placeholder() {
        let t = Template::parse("{0} olarak kararını ver", "Make your decision as {0}").unwrap();
        assert_eq!(t.apply("Vampir olarak kararını ver", up).as_deref(), Some("Make your decision as Vampire"));
        assert_eq!(t.apply("olarak kararını ver", up), None);
        assert_eq!(t.apply("Vampir olarak karar ver", up), None);
    }

    #[test]
    fn several_placeholders_and_reordering() {
        let t = Template::parse("Büyücü sonucu: {0} rolü {1}.", "Seer result: {0} is the {1}.").unwrap();
        assert_eq!(t.apply("Büyücü sonucu: Ali Veli rolü Vampir.", up).as_deref(), Some("Seer result: Ali Veli is the Vampire."));
        let r = Template::parse("{0}. gece başladı.", "Night {0} has begun.").unwrap();
        assert_eq!(r.apply("3. gece başladı.", up).as_deref(), Some("Night 3 has begun."));
        let swap = Template::parse("{0} ve {1}", "{1} & {0}").unwrap();
        assert_eq!(swap.apply("Ali ve Veli", up).as_deref(), Some("Veli & Ali"));
    }

    #[test]
    fn rejects_bad_keys() {
        assert!(Template::parse("no placeholder", "x").is_none());
        assert!(Template::parse("{0}{1} adjacent", "x").is_none());
        assert!(Template::parse("{x} not a number", "x").is_none());
        assert!(Template::parse("{0 unclosed", "x").is_none());
    }

    #[test]
    fn empty_capture_is_no_match() {
        let t = Template::parse("{0} kazandı", "{0} won").unwrap();
        assert_eq!(t.apply(" kazandı", up), None);
        assert_eq!(t.apply("Cellat kazandı", up).as_deref(), Some("Cellat won"));
    }
}
