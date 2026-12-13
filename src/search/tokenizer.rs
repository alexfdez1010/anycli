use std::collections::HashSet;

/// Tokenizes text using identifier-aware splitting.
///
/// Splits on separators (`/`, `.`, `:`, `_`, `-`, whitespace, punctuation) and
/// camelCase/PascalCase boundaries while preserving alphanumeric + digit-letter
/// compounds such as `k8s`, `s3`, `ec2`, and `oauth2`.
/// When a single alphanumeric segment splits into multiple camelCase/PascalCase parts
/// (e.g., `createPullRequest`), it emits the lowercase sub-tokens followed by the
/// joined lowercase compound (`create`, `pull`, `request`, `createpullrequest`).
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current_chunk = String::new();

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current_chunk.push(ch);
        } else if !current_chunk.is_empty() {
            emit_identifier_chunk(&current_chunk, &mut tokens);
            current_chunk.clear();
        }
    }

    if !current_chunk.is_empty() {
        emit_identifier_chunk(&current_chunk, &mut tokens);
    }

    tokens
}

fn emit_identifier_chunk(chunk: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = chunk.chars().collect();
    if chars.is_empty() {
        return;
    }

    let mut sub_tokens: Vec<String> = Vec::new();
    let mut start = 0;

    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let curr = chars[i];
        let next = chars.get(i + 1).copied();

        let split_lower_or_digit_to_upper =
            (prev.is_lowercase() || prev.is_ascii_digit()) && curr.is_uppercase();
        let split_acronym_end =
            prev.is_uppercase() && curr.is_uppercase() && next.is_some_and(|n| n.is_lowercase());

        if split_lower_or_digit_to_upper || split_acronym_end {
            let part: String = chars[start..i]
                .iter()
                .flat_map(|c| c.to_lowercase())
                .collect();
            if !part.is_empty() {
                sub_tokens.push(part);
            }
            start = i;
        }
    }

    let tail: String = chars[start..]
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    if !tail.is_empty() {
        sub_tokens.push(tail);
    }

    if sub_tokens.len() > 1 {
        let joined: String = chars.iter().flat_map(|c| c.to_lowercase()).collect();
        out.extend(sub_tokens);
        out.push(joined);
    } else {
        out.extend(sub_tokens);
    }
}

/// Lightweight, fast English morphological stemmer that protects short and technical tokens.
pub fn stem(token: &str) -> String {
    let w = token.to_lowercase();
    if w.len() <= 3 || !w.is_ascii() || is_protected_token(&w) {
        return w;
    }

    let mut s = strip_plural(&w);
    if s.len() <= 3 || is_protected_token(&s) {
        return s;
    }

    s = strip_derivational_and_verb(&s);
    if s.len() <= 3 || is_protected_token(&s) {
        return s;
    }

    s
}

fn is_protected_token(w: &str) -> bool {
    matches!(
        w,
        "k8s"
            | "sql"
            | "aws"
            | "mcp"
            | "cli"
            | "pg"
            | "pr"
            | "ci"
            | "db"
            | "ui"
            | "io"
            | "s3"
            | "ec2"
            | "dns"
            | "tls"
            | "ssh"
            | "api"
            | "sdk"
            | "jwt"
            | "url"
            | "uri"
            | "env"
            | "doc"
            | "log"
            | "dev"
            | "ops"
            | "ecs"
            | "eks"
            | "rds"
            | "ses"
            | "sns"
            | "sqs"
            | "kms"
            | "iam"
            | "gcs"
            | "gke"
            | "css"
            | "npm"
            | "npx"
            | "pip"
            | "git"
            | "vpc"
            | "cdn"
            | "waf"
            | "acl"
            | "sso"
            | "idp"
            | "mfa"
            | "rbac"
            | "grpc"
            | "rest"
            | "json"
            | "yaml"
            | "toml"
            | "http"
            | "https"
            | "oauth"
            | "oauth2"
            | "auth0"
            | "redis"
            | "postgres"
            | "postgresql"
            | "kubernetes"
            | "prometheus"
            | "devops"
            | "gitops"
            | "mlops"
            | "secops"
            | "status"
            | "alias"
            | "linux"
            | "unix"
            | "macos"
            | "nginx"
            | "axios"
            | "atlas"
            | "nexus"
            | "cors"
            | "wasm"
            | "graphql"
    )
}

fn has_vowel(s: &str) -> bool {
    s.bytes()
        .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
}

fn strip_plural(w: &str) -> String {
    if w.len() >= 5 && w.ends_with("ies") {
        let stem = &w[..w.len() - 3];
        if stem.len() >= 2 && has_vowel(stem) {
            return format!("{stem}y");
        }
        return w.to_string();
    }

    if w.len() >= 6 && w.ends_with("sses") {
        return w[..w.len() - 2].to_string();
    }

    if w.len() >= 5
        && (w.ends_with("shes")
            || w.ends_with("ches")
            || w.ends_with("xes")
            || w.ends_with("zes")
            || w.ends_with("uses")
            || w.ends_with("ases"))
    {
        if w == "databases" || w == "releases" || w == "cases" || w == "phrases" {
            return w[..w.len() - 1].to_string();
        }
        return w[..w.len() - 2].to_string();
    }

    if w.len() >= 4
        && w.ends_with('s')
        && !w.ends_with("ss")
        && !w.ends_with("us")
        && !w.ends_with("is")
    {
        return w[..w.len() - 1].to_string();
    }

    w.to_string()
}

fn strip_derivational_and_verb(w: &str) -> String {
    let mut s = w.to_string();

    if s.len() >= 8
        && (s.ends_with("mentation")
            || s.ends_with("ization")
            || s.ends_with("isation")
            || s.ends_with("uration"))
    {
        let stem = &s[..s.len() - 5];
        if stem.len() >= 4 && has_vowel(stem) {
            s = stem.to_string();
        }
    } else if s.len() >= 7 && s.ends_with("ation") {
        let before_ation = &s[..s.len() - 5];
        if before_ation.ends_with("ic") || before_ation.ends_with("r") || before_ation.len() <= 5 {
            // Keep -at (e.g., migration -> migrat, creation -> creat, authentication -> authenticat)
            let with_at = &s[..s.len() - 3];
            if has_vowel(with_at) {
                s = with_at.to_string();
            }
        } else {
            s = before_ation.to_string();
        }
    } else if s.len() >= 7
        && (s.ends_with("etion")
            || s.ends_with("ution")
            || s.ends_with("ction")
            || s.ends_with("ption")
            || s.ends_with("ntion"))
    {
        let stem = &s[..s.len() - 3];
        if stem.len() >= 4 && has_vowel(stem) {
            s = stem.to_string();
        }
    } else if s.len() >= 7 && s.ends_with("ment") {
        let stem = &s[..s.len() - 4];
        if stem.len() >= 4 && has_vowel(stem) {
            s = stem.to_string();
        }
    } else if s.len() >= 7 && s.ends_with("ness") {
        let stem = &s[..s.len() - 4];
        if stem.len() >= 3 && has_vowel(stem) {
            if let Some(prefix) = stem.strip_suffix('i') {
                s = format!("{prefix}y");
            } else {
                s = stem.to_string();
            }
        }
    } else if s.len() >= 6 && s.ends_with("ing") {
        let stem = &s[..s.len() - 3];
        if stem.len() >= 3 && has_vowel(stem) {
            s = dedup_double_consonant(stem);
        }
    } else if s.len() >= 5 && s.ends_with("ied") {
        let stem = &s[..s.len() - 3];
        if stem.len() >= 2 && has_vowel(stem) {
            s = format!("{stem}y");
        }
    } else if s.len() >= 5 && s.ends_with("ed") {
        let stem = &s[..s.len() - 2];
        if stem.len() >= 3 && has_vowel(stem) {
            s = dedup_double_consonant(stem);
        }
    }

    // Normalize silent trailing 'e' on verbal/derivational stems so
    // `create`/`created`/`creating`/`creation` converge to `creat`.
    if s.len() >= 5
        && (s.ends_with("ate")
            || s.ends_with("ite")
            || s.ends_with("ize")
            || s.ends_with("ise")
            || s.ends_with("ute")
            || s.ends_with("ete")
            || s.ends_with("ure")
            || s.ends_with("ude")
            || s.ends_with("rge")
            || s.ends_with("lve")
            || s.ends_with("rve")
            || s.ends_with("oke")
            || s.ends_with("rse")
            || s.ends_with("che")
            || s.ends_with("ale")
            || s.ends_with("ote")
            || s.ends_with("ode")
            || s.ends_with("ide")
            || s.ends_with("uce")
            || s.ends_with("ade")
            || s.ends_with("age"))
    {
        // Protect common nouns like "image", "page", "stage", "storage", "package", "message", "usage"
        if !matches!(
            s.as_str(),
            "image"
                | "stage"
                | "storage"
                | "package"
                | "message"
                | "usage"
                | "outage"
                | "lineage"
                | "coverage"
                | "node"
                | "code"
                | "mode"
                | "guide"
                | "slide"
                | "side"
                | "site"
                | "route"
                | "state"
                | "rate"
                | "date"
                | "gate"
                | "note"
                | "vote"
                | "scale" // allow scale -> scal? Wait: keep "scale" if needed, or let raw+stem handle it.
        ) {
            s.pop();
        }
    }

    s
}

fn dedup_double_consonant(stem: &str) -> String {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    if len >= 2 && bytes[len - 1] == bytes[len - 2] {
        let ch = bytes[len - 1];
        if matches!(ch, b'b' | b'd' | b'g' | b'm' | b'n' | b'p' | b'r' | b't') {
            return stem[..len - 1].to_string();
        }
    }
    stem.to_string()
}

/// Returns true if `token` is a common English glue word / stopword.
pub fn is_stopword(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "the"
            | "for"
            | "with"
            | "how"
            | "to"
            | "a"
            | "an"
            | "in"
            | "of"
            | "on"
            | "from"
            | "and"
            | "or"
            | "is"
            | "are"
            | "this"
            | "that"
            | "by"
            | "at"
            | "into"
            | "your"
            | "my"
            | "all"
            | "me"
            | "can"
            | "use"
            | "when"
            | "be"
            | "do"
            | "does"
            | "it"
            | "its"
            | "as"
            | "we"
            | "you"
            | "they"
            | "what"
            | "which"
            | "where"
            | "who"
            | "will"
            | "would"
            | "should"
            | "could"
            | "have"
            | "has"
            | "had"
            | "was"
            | "were"
            | "been"
            | "being"
            | "if"
            | "then"
            | "than"
            | "so"
            | "no"
            | "not"
            | "but"
            | "about"
            | "need"
            | "want"
            | "please"
    )
}

/// Returns curated developer & AI-agent synonym expansions for `token`.
///
/// The returned slice does not include `token` itself and is empty if no
/// synonyms are defined.
pub fn expand_synonyms(token: &str) -> &'static [&'static str] {
    match token.to_ascii_lowercase().as_str() {
        "k8s" => &["kubernetes"],
        "kubernetes" => &["k8s"],

        "pr" => &["pull", "request", "pullrequest"],
        "pullrequest" => &["pr", "pull", "request"],
        "pull" => &["pr"],

        "db" => &["database"],
        "database" | "databases" => &["db"],

        "pg" => &["postgres", "postgresql"],
        "postgres" => &["pg", "postgresql"],
        "postgresql" => &["pg", "postgres"],

        "repo" | "repos" => &["repository"],
        "repository" | "repositories" => &["repo"],

        "auth" | "authenticat" => &["authentication", "oauth", "login", "token"],
        "authentication" => &["auth", "oauth", "login", "token"],
        "oauth" | "oauth2" => &["auth", "authentication", "login", "token"],
        "login" => &["auth", "authentication", "oauth", "token"],
        "token" | "tokens" => &["auth", "authentication", "oauth", "login"],

        "ci" => &["pipeline", "workflow", "action"],
        "pipeline" | "pipelines" => &["ci", "workflow", "action"],
        "workflow" | "workflows" => &["ci", "pipeline", "action"],
        "action" | "actions" => &["ci", "pipeline", "workflow"],

        "msg" | "msgs" => &["message"],
        "message" | "messages" => &["msg"],

        "doc" => &["docs", "document", "documentation"],
        "docs" => &["doc", "document", "documentation"],
        "document" | "documents" => &["doc", "docs", "documentation"],
        "documentation" => &["doc", "docs", "document"],

        "env" | "envs" => &["environment"],
        "environment" | "environments" => &["env"],

        "cfg" => &["conf", "config", "configuration"],
        "conf" => &["cfg", "config", "configuration"],
        "config" | "configur" => &["cfg", "conf", "configuration"],
        "configuration" | "configurations" => &["cfg", "conf", "config"],

        "js" => &["javascript"],
        "javascript" => &["js"],
        "ts" => &["typescript"],
        "typescript" => &["ts"],
        "py" => &["python"],
        "python" => &["py"],

        "sec" => &["security"],
        "security" => &["sec"],
        "perf" => &["performance"],
        "performance" => &["perf"],

        "img" | "imgs" => &["image"],
        "image" | "images" => &["img"],
        "err" | "errs" => &["error"],
        "error" | "errors" => &["err"],

        "log" => &["logs", "logging"],
        "logs" => &["log", "logging"],
        "logging" => &["log", "logs"],

        "pay" => &["payment", "invoice", "billing", "charge", "refund"],
        "payment" | "payments" => &["pay", "invoice", "billing", "charge", "refund"],
        "invoice" | "invoices" => &["pay", "payment", "billing", "charge", "refund"],
        "billing" => &["pay", "payment", "invoice", "charge", "refund"],
        "charge" | "charges" => &["pay", "payment", "invoice", "billing", "refund"],
        "refund" | "refunds" => &["pay", "payment", "invoice", "billing", "charge"],

        _ => &[],
    }
}

/// Normalizes an identifier by stripping non-alphanumeric separators and lowercasing.
pub(crate) fn normalize_identifier(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Tokenizes `text` into stemmed sub-tokens without emitting joined camelCase compounds.
/// Useful for bigram/proximity sequences and deduplicating compound splits.
pub(crate) fn tokenize_base_stemmed(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current_chunk = String::new();

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current_chunk.push(ch);
        } else if !current_chunk.is_empty() {
            emit_base_stemmed_chunk(&current_chunk, &mut out);
            current_chunk.clear();
        }
    }

    if !current_chunk.is_empty() {
        emit_base_stemmed_chunk(&current_chunk, &mut out);
    }

    out
}

fn emit_base_stemmed_chunk(chunk: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = chunk.chars().collect();
    if chars.is_empty() {
        return;
    }

    let mut start = 0;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let curr = chars[i];
        let next = chars.get(i + 1).copied();

        let split_lower_or_digit_to_upper =
            (prev.is_lowercase() || prev.is_ascii_digit()) && curr.is_uppercase();
        let split_acronym_end =
            prev.is_uppercase() && curr.is_uppercase() && next.is_some_and(|n| n.is_lowercase());

        if split_lower_or_digit_to_upper || split_acronym_end {
            let part: String = chars[start..i]
                .iter()
                .flat_map(|c| c.to_lowercase())
                .collect();
            if !part.is_empty() {
                out.push(stem(&part));
            }
            start = i;
        }
    }

    let tail: String = chars[start..]
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    if !tail.is_empty() {
        out.push(stem(&tail));
    }
}

#[allow(dead_code)]
fn _unique_preserve_order(tokens: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(tokens.len());
    for t in tokens {
        if seen.insert(t.clone()) {
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenize_identifiers() {
        assert_eq!(
            tokenize("createPullRequest"),
            vec!["create", "pull", "request", "createpullrequest"]
        );
        assert_eq!(
            tokenize("PullRequestService"),
            vec!["pull", "request", "service", "pullrequestservice"]
        );
        assert_eq!(
            tokenize("create_pull_request"),
            vec!["create", "pull", "request"]
        );
        assert_eq!(
            tokenize("k8s-pod-logs/v2:ec2.s3.oauth2"),
            vec!["k8s", "pod", "logs", "v2", "ec2", "s3", "oauth2"]
        );
        assert_eq!(
            tokenize("k8sPodLogs"),
            vec!["k8s", "pod", "logs", "k8spodlogs"]
        );
        assert_eq!(tokenize("XMLParser"), vec!["xml", "parser", "xmlparser"]);
    }

    #[test]
    fn test_stem_protects_technical_and_stems_morphology() {
        for protected in [
            "k8s",
            "sql",
            "aws",
            "mcp",
            "cli",
            "pg",
            "pr",
            "ci",
            "db",
            "ui",
            "io",
            "s3",
            "ec2",
            "dns",
            "tls",
            "ssh",
            "api",
            "sdk",
            "jwt",
            "url",
            "uri",
            "env",
            "doc",
            "log",
            "dev",
            "ops",
            "kubernetes",
            "postgres",
            "redis",
        ] {
            assert_eq!(stem(protected), protected);
        }

        assert_eq!(stem("repositories"), "repository");
        assert_eq!(stem("queries"), "query");
        assert_eq!(stem("processes"), "process");
        assert_eq!(stem("logs"), "log");
        assert_eq!(stem("logging"), "log");
        assert_eq!(stem("deployments"), "deploy");
        assert_eq!(stem("creating"), "creat");
        assert_eq!(stem("created"), "creat");
        assert_eq!(stem("create"), "creat");
        assert_eq!(stem("documentation"), "document");
        assert_eq!(stem("configuration"), "configur");
        assert_eq!(stem("darkness"), "dark");
    }

    #[test]
    fn test_stopwords_and_synonyms() {
        assert!(is_stopword("the"));
        assert!(is_stopword("how"));
        assert!(!is_stopword("kubernetes"));
        assert!(expand_synonyms("k8s").contains(&"kubernetes"));
        assert!(expand_synonyms("kubernetes").contains(&"k8s"));
        assert!(expand_synonyms("pr").contains(&"pullrequest"));
        assert!(expand_synonyms("pg").contains(&"postgresql"));
        assert!(expand_synonyms("pay").contains(&"refund"));
    }
}
