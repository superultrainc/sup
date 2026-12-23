//! CLI PR argument parsing and zsh completions.

use std::collections::{HashMap, HashSet};
use std::process::Command;

use anyhow::{Result, bail};

use crate::model::{Owner, PR, Pull, Repository};

/// Parses a PR URL, `owner/repo#N`, `repo#N`, `repo [words...] N`, or `N`/`#N` (origin remote).
pub fn parse_pr_args(args: &[String], prs: &[PR], orgs: &[String]) -> Result<PR> {
    let (mut slug, num) = match args.len() {
        0 => bail!("expected a PR"),
        1 => {
            let s = args[0]
                .strip_prefix("https://")
                .or_else(|| args[0].strip_prefix("http://"))
                .unwrap_or(&args[0])
                .trim_end_matches('/');
            if let Some(rest) = s.strip_prefix("github.com/") {
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() < 4 || parts[2] != "pull" {
                    bail!("not a PR URL: {}", args[0]);
                }
                (format!("{}/{}", parts[0], parts[1]), parts[3].to_string())
            } else if let Some(i) = s.rfind('#')
                && i > 0
            {
                (s[..i].to_string(), s[i + 1..].to_string())
            } else {
                let n = s.trim_start_matches('#').to_string();
                let slug = origin_slug()?;
                (slug, n)
            }
        }
        _ => (
            args[..args.len() - 1].join(" "),
            args[args.len() - 1].trim_start_matches('#').to_string(),
        ),
    };

    let n_res = num.parse::<i64>();
    let n_for_resolve = n_res.clone().unwrap_or(0);
    if !slug.contains('/') {
        slug = resolve_repo(&slug, n_for_resolve, prs, orgs)?;
    }

    let n = match n_res {
        Ok(v) if v > 0 => v,
        _ => bail!(
            "can't parse PR {:?} (use a URL, owner/repo#N, repo N, or N inside a repo)",
            args.join(" ")
        ),
    };

    let Some((owner, name)) = slug.split_once('/') else {
        bail!(
            "can't parse PR {:?} (use a URL, owner/repo#N, repo N, or N inside a repo)",
            args.join(" ")
        );
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        bail!(
            "can't parse PR {:?} (use a URL, owner/repo#N, repo N, or N inside a repo)",
            args.join(" ")
        );
    }

    Ok(PR::from(Pull {
        number: n,
        repository: Repository {
            name: name.to_string(),
            owner: Owner {
                login: owner.to_string(),
            },
        },
        ..Default::default()
    }))
}

/// Maps a repo query to `owner/repo` using listed PRs, else the single org.
/// Tries exact, then substring, then subsequence; ties break by matching PR number `n`.
pub fn resolve_repo(q: &str, n: i64, prs: &[PR], orgs: &[String]) -> Result<String> {
    let nq = norm_repo(q);
    let mut tiers: [Vec<String>; 3] = Default::default();
    let mut seen = HashSet::new();

    for pr in prs {
        let slug = pr.slug();
        if !seen.insert(slug.clone()) {
            continue;
        }
        let name = norm_repo(&pr.repository.name);
        if name == nq {
            tiers[0].push(slug);
        } else if name.contains(&nq) {
            tiers[1].push(slug);
        } else if is_subseq(&nq, &name) {
            tiers[2].push(slug);
        }
    }

    for mut m in tiers {
        if m.len() > 1 && n > 0 {
            let has: Vec<String> = m
                .iter()
                .filter(|slug| prs.iter().any(|pr| pr.number == n && &pr.slug() == *slug))
                .cloned()
                .collect();
            if has.len() == 1 {
                m = has;
            }
        }
        if m.len() == 1 {
            return Ok(m.remove(0));
        }
        if m.len() > 1 {
            m.sort();
            bail!("{:?} matches {}", q, m.join(", "));
        }
    }

    if orgs.len() == 1 && !q.contains(' ') {
        return Ok(format!("{}/{}", orgs[0], q));
    }
    bail!("unknown repo {:?}", q)
}

pub fn norm_repo(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn is_subseq(sub: &str, s: &str) -> bool {
    let mut rest = s;
    for ch in sub.chars() {
        let Some(idx) = rest.find(ch) else {
            return false;
        };
        rest = &rest[idx + ch.len_utf8()..];
    }
    true
}

pub fn origin_slug() -> Result<String> {
    let out = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .output();
    match out {
        Ok(o) if o.status.success() => slug_from_remote(String::from_utf8_lossy(&o.stdout).trim()),
        _ => bail!("not in a git repo with an origin remote"),
    }
}

pub fn slug_from_remote(url: &str) -> Result<String> {
    let Some((_, mut path)) = url.split_once("github.com") else {
        bail!("origin is not a GitHub remote: {url}");
    };
    if let Some(i) = path.find([':', '/']) {
        path = &path[i + 1..];
    }
    Ok(path.trim_matches('/').trim_end_matches(".git").to_string())
}

pub fn completions(repo: &str, prs: &[PR], orgs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |id: String, title: &str| {
        out.push(format!("{id}:{}", title.replace(':', r"\:")));
    };

    if !repo.is_empty() {
        let Ok(slug) = resolve_repo(repo, 0, prs, orgs) else {
            return out;
        };
        for pr in prs {
            if pr.slug() == slug {
                add(pr.number.to_string(), &pr.title);
            }
        }
        return out;
    }

    let mut owners: HashMap<&str, HashSet<&str>> = HashMap::new();
    for pr in prs {
        owners
            .entry(&pr.repository.name)
            .or_default()
            .insert(&pr.repository.owner.login);
    }

    for pr in prs {
        let mut id = format!("{}#{}", pr.repository.name, pr.number);
        if owners
            .get(pr.repository.name.as_str())
            .is_some_and(|s| s.len() > 1)
        {
            id = format!("{}/{id}", pr.repository.owner.login);
        }
        add(id, &pr.title);
    }
    out
}

/// zsh completion for `bin`. It reads the local cache only, so tab stays instant.
pub fn zsh_completion(bin: &str) -> String {
    // Its own function name, so loading sup's and sup-gpui's completions keeps both.
    ZSH_COMPLETION
        .replace("@FN@", &format!("_{}", bin.replace('-', "_")))
        .replace("@BIN@", bin)
}

const ZSH_COMPLETION: &str = r#"@FN@() {
  local -a prs
  _arguments '(-m --mine)'{-m,--mine}'[show PRs involving you]' \
    '1:PR:{prs=(${(f)"$(command @BIN@ --complete 2>/dev/null)"}); _describe PR prs}' \
    '2:PR:{prs=(${(f)"$(command @BIN@ --complete $line[1] 2>/dev/null)"}); _describe PR prs}'
}
(( $+functions[compdef] )) || { autoload -Uz compinit && compinit -i }
compdef @FN@ @BIN@
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_pr(owner: &str, repo: &str, n: i64, title: &str) -> PR {
        PR::from(Pull {
            number: n,
            title: title.to_string(),
            repository: Repository {
                name: repo.to_string(),
                owner: Owner {
                    login: owner.to_string(),
                },
            },
            ..Default::default()
        })
    }

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    // A plain ~/.zshrc never runs compinit, and compdef doesn't exist until it does.
    #[test]
    fn completion_loads_in_a_bare_zsh() {
        let home = tempfile::tempdir().unwrap();
        for setup in ["", "autoload -Uz compinit && compinit -i\n"] {
            let script = format!("{setup}{}print -r -- $_comps[sup]", zsh_completion("sup"));
            let out = std::process::Command::new("zsh")
                .args(["-f", "-c", &script])
                .env("HOME", home.path())
                .env("ZDOTDIR", home.path())
                .output();
            let Ok(out) = out else { return }; // no zsh on this machine
            assert_eq!(String::from_utf8_lossy(&out.stderr), "");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "_sup\n");
        }
    }

    #[test]
    fn test_parse_pr_args() {
        let prs = vec![
            repo_pr("acme", "web", 1, ""),
            repo_pr("acme", "web-api", 2, ""),
            repo_pr("acme", "api-docs", 3, ""),
        ];

        for args in [
            vec!["https://github.com/acme/web/pull/42"],
            vec!["https://github.com/acme/web/pull/42/files"],
            vec!["github.com/acme/web/pull/42/"],
            vec!["acme/web#42"],
            vec!["web#42"],
            vec!["web", "42"],
            vec!["WEB", "#42"],
        ] {
            let pr = parse_pr_args(&s(&args), &prs, &[]).unwrap();
            assert_eq!(pr.number, 42);
            assert_eq!(pr.repository.owner.login, "acme");
            assert_eq!(pr.repository.name, "web");
        }

        let pr = parse_pr_args(&s(&["docs", "7"]), &prs, &[]).unwrap();
        assert_eq!(pr.repository.name, "api-docs");

        let pr = parse_pr_args(&s(&["other", "7"]), &prs, &["acme".into()]).unwrap();
        assert_eq!(pr.repository.owner.login, "acme");
        assert_eq!(pr.repository.name, "other");

        let apps = vec![
            repo_pr("s", "homerow-macos", 5, ""),
            repo_pr("s", "kestrel-macos", 112, ""),
            repo_pr("s", "kestrel-ios", 6, ""),
        ];
        for args in [
            vec!["macos", "112"],
            vec!["kestrelmacos", "112"],
            vec!["kestrel", "macos", "112"],
            vec!["kesmac", "112"],
            vec!["kestrel-macos#9"],
        ] {
            let pr = parse_pr_args(&s(&args), &apps, &[]).unwrap();
            assert_eq!(pr.repository.name, "kestrel-macos");
        }
        assert!(parse_pr_args(&s(&["macos", "9"]), &apps, &[]).is_err());

        for args in [
            vec!["acme/web#x"],
            vec!["api", "1"],
            vec!["nope#42"],
            vec!["https://github.com/acme/web/issues/42"],
            vec!["a/b/c#1"],
            vec!["a", "b", "c"],
        ] {
            assert!(
                parse_pr_args(&s(&args), &prs, &[]).is_err(),
                "expected error for {:?}",
                args
            );
        }
    }

    #[test]
    fn test_completions() {
        let one = vec![
            repo_pr("acme", "web", 1, "Fix: login"),
            repo_pr("acme", "api", 2, "Add x"),
        ];
        assert_eq!(
            completions("", &one, &[]),
            vec![r"web#1:Fix\: login", "api#2:Add x"]
        );
        assert_eq!(completions("ap", &one, &[]), vec!["2:Add x"]);

        let mut two = one;
        two.push(repo_pr("other", "cli", 3, "Bump"));
        two.push(repo_pr("other", "web", 4, "Dup"));
        assert_eq!(
            completions("", &two, &[]),
            vec![
                r"acme/web#1:Fix\: login",
                "api#2:Add x",
                "cli#3:Bump",
                "other/web#4:Dup",
            ]
        );
    }

    #[test]
    fn test_slug_from_remote() {
        for url in [
            "git@github.com:acme/web.git",
            "https://github.com/acme/web.git",
            "https://github.com/acme/web",
            "git@github.com-work:acme/web.git",
            "ssh://git@github.com/acme/web.git",
        ] {
            assert_eq!(slug_from_remote(url).unwrap(), "acme/web");
        }
    }
}
