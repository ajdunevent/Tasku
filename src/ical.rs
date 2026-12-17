//! A minimal iCalendar reader and writer. Properties keep their order and
//! parameters, so whatever Tasku doesn't understand is written back as it was.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Property {
    pub fn new(name: &str, value: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            params: Vec::new(),
            value: value.into(),
        }
    }

    pub fn with_param(mut self, name: &str, value: &str) -> Self {
        self.params.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The value as TEXT, unescaped.
    pub fn text(&self) -> String {
        unescape(&self.value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    pub name: String,
    pub props: Vec<Property>,
    pub children: Vec<Component>,
}

impl Component {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            props: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn prop(&self, name: &str) -> Option<&Property> {
        self.props
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn props_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Property> + 'a {
        self.props
            .iter()
            .filter(move |p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn remove(&mut self, name: &str) {
        self.props.retain(|p| !p.name.eq_ignore_ascii_case(name));
    }

    /// Replaces the first property of that name, or appends it; `None`
    /// removes every property of that name.
    pub fn set(&mut self, name: &str, prop: Option<Property>) {
        match prop {
            None => self.remove(name),
            Some(prop) => {
                match self
                    .props
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name))
                {
                    Some(index) => {
                        self.props[index] = prop;
                        let mut seen = false;
                        self.props.retain(|p| {
                            if !p.name.eq_ignore_ascii_case(name) {
                                return true;
                            }
                            let keep = !seen;
                            seen = true;
                            keep
                        });
                    }
                    None => self.props.push(prop),
                }
            }
        }
    }

    pub fn set_text(&mut self, name: &str, value: Option<&str>) {
        self.set(name, value.map(|value| Property::new(name, escape(value))));
    }

    pub fn child(&self, name: &str) -> Option<&Component> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Component> {
        self.children
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn to_ics(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        out.push_str(&fold(&format!("BEGIN:{}", self.name)));
        for prop in &self.props {
            let mut line = prop.name.clone();
            for (key, value) in &prop.params {
                line.push(';');
                line.push_str(key);
                line.push('=');
                if value.contains([':', ';', ',']) {
                    line.push('"');
                    line.push_str(value);
                    line.push('"');
                } else {
                    line.push_str(value);
                }
            }
            line.push(':');
            line.push_str(&prop.value);
            out.push_str(&fold(&line));
        }
        for child in &self.children {
            child.write(out);
        }
        out.push_str(&fold(&format!("END:{}", self.name)));
    }
}

/// Lines longer than 75 octets continue on the next line after a space,
/// split on a character boundary.
fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut width = 0;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += len;
    }
    out.push_str("\r\n");
    out
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            ch => out.push(ch),
        }
    }
    out
}

pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Splits a comma-separated TEXT value, honoring escaped commas.
pub fn split_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ',' {
            items.push(unescape(&current));
            current.clear();
        } else {
            current.push(ch);
        }
    }
    items.push(unescape(&current));
    items
        .into_iter()
        .filter(|item| !item.trim().is_empty())
        .collect()
}

fn parse_line(line: &str) -> Option<Property> {
    let mut in_quotes = false;
    let mut colon = None;
    for (index, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in head.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => parts.push(std::mem::take(&mut current)),
            ch => current.push(ch),
        }
    }
    parts.push(current);
    let mut parts = parts.into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            Some((key.trim().to_ascii_uppercase(), value.to_owned()))
        })
        .collect();
    Some(Property {
        name,
        params,
        value: value.to_owned(),
    })
}

/// Reads the first top-level component, usually a VCALENDAR.
pub fn parse(text: &str) -> Option<Component> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
            }
        } else if !raw.is_empty() {
            lines.push(raw.to_owned());
        }
    }
    let mut stack: Vec<Component> = Vec::new();
    for line in lines {
        let Some(prop) = parse_line(&line) else {
            continue;
        };
        match prop.name.as_str() {
            "BEGIN" => stack.push(Component::new(&prop.value.trim().to_ascii_uppercase())),
            "END" => {
                let done = stack.pop()?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => return Some(done),
                }
            }
            _ => {
                if let Some(current) = stack.last_mut() {
                    current.props.push(prop);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nBEGIN:VTODO\r\nUID:abc\r\nSUMMARY:Buy milk\\, eggs\r\nDESCRIPTION:Line one\\nLine two with a long tail that goes on and on and on \r\n and wraps\r\nCATEGORIES:home,errands\r\nX-CUSTOM;X-PARAM=\"a:b\":kept\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;RELATED=END:-PT15M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

    #[test]
    fn parses_folded_lines_and_params() {
        let cal = parse(SAMPLE).unwrap();
        assert_eq!(cal.name, "VCALENDAR");
        let todo = cal.child("VTODO").unwrap();
        assert_eq!(todo.prop("SUMMARY").unwrap().text(), "Buy milk, eggs");
        assert_eq!(
            todo.prop("DESCRIPTION").unwrap().text(),
            "Line one\nLine two with a long tail that goes on and on and on and wraps"
        );
        assert_eq!(todo.prop("X-CUSTOM").unwrap().param("x-param"), Some("a:b"));
        assert_eq!(
            split_list(&todo.prop("CATEGORIES").unwrap().value),
            vec!["home", "errands"]
        );
        let alarm = todo.child("VALARM").unwrap();
        assert_eq!(alarm.prop("TRIGGER").unwrap().param("RELATED"), Some("END"));
    }

    #[test]
    fn writes_back_what_it_read() {
        let cal = parse(SAMPLE).unwrap();
        let again = parse(&cal.to_ics()).unwrap();
        assert_eq!(cal, again);
    }

    #[test]
    fn folds_long_lines_on_char_boundaries() {
        let mut todo = Component::new("VTODO");
        todo.set_text("SUMMARY", Some(&"é".repeat(60)));
        let text = todo.to_ics();
        assert!(
            text.lines()
                .all(|line| line.trim_end_matches('\r').len() <= 75)
        );
        let back = parse(&text).unwrap();
        assert_eq!(back.prop("SUMMARY").unwrap().text(), "é".repeat(60));
    }

    #[test]
    fn set_replaces_and_removes() {
        let mut todo = Component::new("VTODO");
        todo.props.push(Property::new("X-A", "1"));
        todo.props.push(Property::new("X-A", "2"));
        todo.set("x-a", Some(Property::new("X-A", "3")));
        assert_eq!(todo.props_named("X-A").count(), 1);
        assert_eq!(todo.prop("X-A").unwrap().value, "3");
        todo.set("X-A", None);
        assert!(todo.prop("X-A").is_none());
    }
}
