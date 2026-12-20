//! What a piece of copied text looks like (a link, a colour, code, …), so
//! the UI can give each kind its own icon and preview. Heuristic and cheap:
//! it only looks at the first few thousand characters.

/// Presentation kind of a clip. Images are always [`Flavor::Image`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Flavor {
    #[default]
    Text,
    Link,
    Email,
    Color,
    Path,
    Code,
    Image,
}

impl Flavor {
    /// Short human name ("Link", "Code", …).
    pub fn label(self) -> &'static str {
        match self {
            Flavor::Text => "Text",
            Flavor::Link => "Link",
            Flavor::Email => "Email address",
            Flavor::Color => "Color",
            Flavor::Path => "File path",
            Flavor::Code => "Code",
            Flavor::Image => "Image",
        }
    }
}

const SCAN_CHARS: usize = 4000;

/// Classifies copied text.
pub fn classify(text: &str) -> Flavor {
    let head: String = text.chars().take(SCAN_CHARS).collect();
    let t = head.trim();
    if t.is_empty() {
        return Flavor::Text;
    }
    let single = !t.contains('\n');
    if single && !t.contains(' ') {
        if is_link(t) {
            return Flavor::Link;
        }
        if is_email(t) {
            return Flavor::Email;
        }
        if is_path(t) {
            return Flavor::Path;
        }
    }
    if single && parse_color(t).is_some() {
        return Flavor::Color;
    }
    if looks_like_code(t) {
        return Flavor::Code;
    }
    Flavor::Text
}

/// The address to open for a copied link ("www.…" gets `https://`), or
/// `None` if the text is not a single link. Only web, FTP and file links.
pub fn link_url(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) || !is_link(t) {
        return None;
    }
    if t.len() >= 4 && t[..4].eq_ignore_ascii_case("www.") {
        Some(format!("https://{t}"))
    } else {
        Some(t.to_string())
    }
}

fn is_link(t: &str) -> bool {
    let lower = t.to_ascii_lowercase();
    let rest = ["https://", "http://", "ftp://", "file://"]
        .iter()
        .find_map(|p| lower.strip_prefix(p));
    match rest {
        Some(r) => !r.is_empty(),
        // "www.example.com/…" without a scheme.
        None => lower.starts_with("www.") && lower[4..].contains('.'),
    }
}

fn is_email(t: &str) -> bool {
    let t = t.strip_prefix("mailto:").unwrap_or(t);
    let Some((user, domain)) = t.split_once('@') else {
        return false;
    };
    !user.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && t.chars()
            .all(|c| c.is_alphanumeric() || "@._%+-".contains(c))
}

fn is_path(t: &str) -> bool {
    (t.starts_with('/') || t.starts_with("~/") || t.starts_with("./") || t.starts_with("../"))
        && t.len() > 1
        && t[1..].contains(|c: char| c.is_alphanumeric())
}

/// Shell commands people commonly copy; a single line starting with one of
/// these is shown as code.
const COMMANDS: &[&str] = &[
    "sudo",
    "git",
    "docker",
    "kubectl",
    "helm",
    "npm",
    "npx",
    "yarn",
    "pnpm",
    "cargo",
    "rustup",
    "pip",
    "pip3",
    "python",
    "python3",
    "node",
    "go",
    "make",
    "cmake",
    "apt",
    "apt-get",
    "dnf",
    "pacman",
    "flatpak",
    "snap",
    "systemctl",
    "journalctl",
    "ssh",
    "scp",
    "rsync",
    "curl",
    "wget",
    "cd",
    "ls",
    "cat",
    "grep",
    "find",
    "chmod",
    "chown",
    "mkdir",
    "rm",
    "cp",
    "mv",
    "tar",
    "export",
    "echo",
    "terraform",
    "ansible",
    "gcloud",
    "aws",
    "az",
    "psql",
    "mysql",
    "redis-cli",
    "ffmpeg",
];

/// Command names that are also everyday English words.
const ENGLISH_WORDS: &[&str] = &[
    "go", "make", "find", "cat", "echo", "snap", "apt", "export", "node",
];

const CODE_WORDS: &[&str] = &[
    "fn ",
    "def ",
    "class ",
    "import ",
    "from ",
    "function ",
    "const ",
    "let ",
    "var ",
    "return ",
    "#include",
    "public ",
    "private ",
    "package ",
    "SELECT ",
    "select ",
    "INSERT ",
    "UPDATE ",
    "CREATE ",
    "async ",
    "await ",
    "impl ",
    "struct ",
    "use ",
    "print(",
    "console.",
];

fn looks_like_code(t: &str) -> bool {
    let first = t.lines().next().unwrap_or("").trim();
    let first_word = first
        .trim_start_matches("$ ")
        .split_whitespace()
        .next()
        .unwrap_or("");
    if first.starts_with("$ ") || first.starts_with("#!") {
        return true;
    }
    if COMMANDS.contains(&first_word) && first.is_ascii() {
        // "go to the store" is English; "go build ./..." is a command.
        let shellish = first.contains(|c: char| "-/.=|><&$:~".contains(c));
        if shellish || !ENGLISH_WORDS.contains(&first_word) {
            return true;
        }
    }
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut score = 0usize;
    for l in &lines {
        let s = l.trim_end();
        if s.ends_with(';') || s.ends_with('{') || s.ends_with('}') || s.ends_with("):") {
            score += 2;
        }
        if l.starts_with("    ") || l.starts_with('\t') {
            score += 1;
        }
        if CODE_WORDS.iter().any(|w| s.trim_start().starts_with(w)) {
            score += 2;
        }
        if s.contains("=>")
            || s.contains("->")
            || s.contains("::")
            || s.contains("==")
            || s.contains("!=")
        {
            score += 1;
        }
    }
    // Prose rarely scores; one strong signal per line on average is code.
    let symbols = t.chars().filter(|c| "{}[]();=<>".contains(*c)).count();
    let dense = symbols * 12 > t.chars().count();
    score >= lines.len().max(2) || (dense && score >= 2)
}

/// Parses CSS-style colours: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`,
/// `rgb(r, g, b)` and `rgba(r, g, b, a)`. Returns RGBA bytes.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let nib = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| v * 17);
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return match hex.len() {
            3 => Some([nib(0)?, nib(1)?, nib(2)?, 255]),
            4 => Some([nib(0)?, nib(1)?, nib(2)?, nib(3)?]),
            6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
            8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
            _ => None,
        };
    }
    let lower = s.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let mut out = [0, 0, 0, 255];
    for (i, p) in parts.iter().take(3).enumerate() {
        out[i] = p.parse::<u8>().ok()?;
    }
    if let Some(a) = parts.get(3) {
        let a: f64 = a.parse().ok()?;
        if !(0.0..=1.0).contains(&a) {
            return None;
        }
        out[3] = (a * 255.0).round() as u8;
    }
    Some(out)
}

/// "#3584E4" and "rgb(53, 132, 228)" / "hsl(213, 76%, 55%)" for a colour.
pub fn color_formats(c: [u8; 4]) -> (String, String, String) {
    let [r, g, b, a] = c;
    let hex = if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    };
    let rgb = format!("rgb({r}, {g}, {b})");
    let (rf, gf, bf) = (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    );
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d == 0.0 {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - (2.0 * l - 1.0).abs());
        let h = if max == rf {
            60.0 * (((gf - bf) / d).rem_euclid(6.0))
        } else if max == gf {
            60.0 * ((bf - rf) / d + 2.0)
        } else {
            60.0 * ((rf - gf) / d + 4.0)
        };
        (h, s)
    };
    let hsl = format!("hsl({:.0}, {:.0}%, {:.0}%)", h, s * 100.0, l * 100.0);
    (hex, rgb, hsl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_emails_paths() {
        assert_eq!(classify("https://github.com/memora"), Flavor::Link);
        assert_eq!(
            link_url("  https://github.com/rwin96/memora\n"),
            Some("https://github.com/rwin96/memora".into())
        );
        assert_eq!(
            link_url("www.example.com/a?b=1"),
            Some("https://www.example.com/a?b=1".into())
        );
        assert_eq!(
            link_url("WWW.Example.com"),
            Some("https://WWW.Example.com".into())
        );
        assert_eq!(
            link_url("https://fa.wikipedia.org/wiki/ایران").as_deref(),
            Some("https://fa.wikipedia.org/wiki/ایران")
        );
        assert_eq!(link_url("see https://example.com"), None);
        assert_eq!(link_url("https://a.com\nhttps://b.com"), None);
        assert_eq!(link_url("javascript:alert(1)"), None);
        assert_eq!(link_url("hello world"), None);
        assert_eq!(link_url("https://"), None);
        assert_eq!(classify("  www.example.com/a  "), Flavor::Link);
        assert_eq!(classify("see https://x.org for more"), Flavor::Text);
        assert_eq!(classify("ali@example.ir"), Flavor::Email);
        assert_eq!(classify("mailto:ali@example.ir"), Flavor::Email);
        assert_eq!(classify("@handle"), Flavor::Text);
        assert_eq!(classify("/etc/fstab"), Flavor::Path);
        assert_eq!(classify("~/notes/todo.md"), Flavor::Path);
        assert_eq!(classify("/"), Flavor::Text);
    }

    #[test]
    fn colors() {
        assert_eq!(classify("#3584e4"), Flavor::Color);
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#3584E480"), Some([0x35, 0x84, 0xE4, 0x80]));
        assert_eq!(parse_color("rgb(1, 2, 3)"), Some([1, 2, 3, 255]));
        assert_eq!(parse_color("rgba(1,2,3,0.5)"), Some([1, 2, 3, 128]));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#ggg"), None);
        assert_eq!(classify("#hashtag"), Flavor::Text);
        let (hex, rgb, hsl) = color_formats([53, 132, 228, 255]);
        assert_eq!(hex, "#3584E4");
        assert_eq!(rgb, "rgb(53, 132, 228)");
        assert_eq!(hsl, "hsl(213, 76%, 55%)");
    }

    #[test]
    fn code() {
        assert_eq!(
            classify("kubectl get pods -n production --watch"),
            Flavor::Code
        );
        assert_eq!(classify("docker compose up -d --build"), Flavor::Code);
        assert_eq!(classify("$ ls -la"), Flavor::Code);
        assert_eq!(
            classify("def greet(name):\n    return f\"Hello, {name}!\"\nprint(greet(\"Memora\"))"),
            Flavor::Code
        );
        assert_eq!(
            classify("fn main() {\n    println!(\"hi\");\n}"),
            Flavor::Code
        );
        assert_eq!(classify("SELECT * FROM clips WHERE id = 1;"), Flavor::Code);
    }

    #[test]
    fn prose_stays_text() {
        assert_eq!(
            classify("Meeting moved to 10am tomorrow. Bring the report."),
            Flavor::Text
        );
        assert_eq!(
            classify("سلام! جلسه فردا ساعت ۱۰ صبح برگزار می‌شود."),
            Flavor::Text
        );
        assert_eq!(
            classify("Dear team,\n\nThanks for the update.\nBest,\nAli"),
            Flavor::Text
        );
        assert_eq!(classify("go to the store and buy milk"), Flavor::Text);
        assert_eq!(classify("make sure the report is ready"), Flavor::Text);
        assert_eq!(classify("go build ./..."), Flavor::Code);
        assert_eq!(classify("git status"), Flavor::Code);
    }
}
