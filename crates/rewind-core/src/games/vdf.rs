#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Text(String),
    Section(Vec<(String, Vdf)>),
}

impl Vdf {
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        self.entries()
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Vdf::Text(text) => Some(text),
            Vdf::Section(_) => None,
        }
    }

    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Section(entries) => entries,
            Vdf::Text(_) => &[],
        }
    }
}

pub fn parse(text: &str) -> Option<Vdf> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut tokens = Tokens(text.chars().peekable());
    let entries = section(&mut tokens, 0)?;
    Some(Vdf::Section(entries))
}

enum Token {
    Open,
    Close,
    Text(String),
    Broken,
}

const MAX_DEPTH: usize = 32;

struct Tokens<'a>(std::iter::Peekable<std::str::Chars<'a>>);

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        loop {
            let next = *self.0.peek()?;
            match next {
                c if c.is_whitespace() => {
                    self.0.next();
                }
                '/' if self.0.clone().nth(1) == Some('/') => {
                    while self.0.next_if(|&c| c != '\n').is_some() {}
                }
                '{' => {
                    self.0.next();
                    return Some(Token::Open);
                }
                '}' => {
                    self.0.next();
                    return Some(Token::Close);
                }
                '"' => {
                    self.0.next();
                    return Some(self.quoted().map_or(Token::Broken, Token::Text));
                }
                _ => {
                    let mut text = String::new();
                    while let Some(c) = self
                        .0
                        .next_if(|&c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"'))
                    {
                        text.push(c);
                    }
                    if !text.starts_with('[') {
                        return Some(Token::Text(text));
                    }
                }
            }
        }
    }
}

impl Tokens<'_> {
    fn quoted(&mut self) -> Option<String> {
        let mut text = String::new();
        loop {
            match self.0.next()? {
                '"' => return Some(text),
                '\\' => match self.0.next()? {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    other => text.push(other),
                },
                c => text.push(c),
            }
        }
    }
}

fn section(tokens: &mut Tokens, depth: usize) -> Option<Vec<(String, Vdf)>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let nested = depth > 0;
    let mut entries = Vec::new();
    loop {
        let key = match tokens.next() {
            Some(Token::Text(key)) => key,
            Some(Token::Close) if nested => return Some(entries),
            None if !nested => return Some(entries),
            _ => return None,
        };
        let value = match tokens.next()? {
            Token::Text(text) => Vdf::Text(text),
            Token::Open => Vdf::Section(section(tokens, depth + 1)?),
            Token::Close | Token::Broken => return None,
        };
        entries.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_app_manifest() {
        let text = r#"
"AppState"
{
	"appid"		"252950"
	"name"		"Rocket League"
	"installdir"		"rocketleague"
	"UserConfig"
	{
		"language"		"english"
	}
}
"#;
        let root = parse(text).unwrap();
        let app = root.get("appstate").unwrap();
        assert_eq!(app.get("name").and_then(Vdf::text), Some("Rocket League"));
        assert_eq!(
            app.get("INSTALLDIR").and_then(Vdf::text),
            Some("rocketleague")
        );
        assert_eq!(
            app.get("UserConfig")
                .and_then(|c| c.get("language"))
                .and_then(Vdf::text),
            Some("english")
        );
    }

    #[test]
    fn handles_escapes_comments_and_conditions() {
        let text = "// comment\n\"a\" { \"path\" \"C:\\\\Games\\\\Steam\" \"q\" \"say \\\"hi\\\"\" [$WIN32] }";
        let root = parse(text).unwrap();
        let a = root.get("a").unwrap();
        assert_eq!(a.get("path").and_then(Vdf::text), Some("C:\\Games\\Steam"));
        assert_eq!(a.get("q").and_then(Vdf::text), Some("say \"hi\""));
    }

    #[test]
    fn rejects_broken_files() {
        assert_eq!(parse("\"a\" { \"b\" \"c\""), None);
        assert_eq!(parse("\"a\""), None);
        assert_eq!(parse("}"), None);
        assert_eq!(parse("\"a\" \"b"), None);
        assert_eq!(parse(&"\"a\" {".repeat(100)), None);
        assert!(parse("\u{feff}\"a\" \"b\"").is_some_and(|v| v.get("a").is_some()));
        assert_eq!(parse(""), Some(Vdf::Section(Vec::new())));
    }
}
