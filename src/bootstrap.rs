//! Bootstrap flow — clone bare repo, generate local.toml, initial deploy
//!
//! `nit bootstrap <url>` takes a fresh machine from zero to fully configured.

use crate::config::{FleetConfig, GitStrategy, expand_tilde};
use crate::git;
use crate::syncbase;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Normalize a GitHub clone URL to SSH form.
///
/// HTTPS GitHub URLs fail non-interactive auth (cron, launchd, no credential
/// helper) for private repos. SSH is the fleet convention. This helper rewrites
/// `https://github.com/USER/REPO[.git]` → `git@github.com:USER/REPO[.git]`.
/// Non-GitHub URLs and already-SSH URLs are returned unchanged.
pub fn normalize_remote_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://github.com/") {
        format!("git@github.com:{}", rest)
    } else {
        url.to_string()
    }
}

/// Run the bootstrap process
pub fn run_bootstrap(url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let home = dirs::home_dir().expect("cannot determine home directory");
    let git_dir = git::bare_git_dir();
    let config_dir = expand_tilde("~/.config/nit");
    let local_toml_path = config_dir.join("local.toml");

    // Normalize HTTPS GitHub URLs to SSH (fleet convention — HTTPS auth fails
    // non-interactively for private repos)
    let normalized_url = normalize_remote_url(url);
    if normalized_url != url {
        eprintln!(
            "nit: normalized clone URL → {} (SSH preferred for non-interactive auth)",
            normalized_url
        );
    }
    let url = normalized_url.as_str();

    // Step 1: Clone as bare repo (or skip if already exists)
    if git_dir.exists() {
        eprintln!("nit: bare repo already exists at {}", git_dir.display());
        eprintln!("nit: pulling latest...");
        git::exec_git_with(&GitStrategy::Bare, &["pull"])?;
    } else {
        eprintln!("nit: cloning {} as bare repo...", url);
        fs::create_dir_all(git_dir.parent().unwrap())?;

        let status = Command::new("git")
            .arg("clone")
            .arg("--bare")
            .arg(url)
            .arg(&git_dir)
            .status()?;

        if !status.success() {
            return Err("git clone failed".into());
        }

        // Configure the bare repo to track the remote
        git::exec_git_with(
            &GitStrategy::Bare,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        )?;
    }

    // Step 2: Checkout files to $HOME (work tree). `--force` writes over files that
    // are there already (a new machine's own ~/.zshrc), so keep those first.
    eprintln!("nit: checking out files to {}...", home.display());
    keep_files_in_the_way(&git_dir, &home)?;
    git::exec_git_with(&GitStrategy::Bare, &["checkout", "--force"])?;

    // Step 2a: Set master to track origin/master with merge (not rebase) semantics.
    // Without this, the first `nit update` (which calls `git pull`) fails with
    // "no tracking information" or "cannot pull with rebase: unstaged changes"
    // when the work tree has any local edits. Merge mode is more forgiving for
    // dotfiles workflow where target files routinely diverge slightly from HEAD.
    let _ = git::exec_git_with(
        &GitStrategy::Bare,
        &["branch", "--set-upstream-to=origin/master", "master"],
    );
    let _ = git::exec_git_with(
        &GitStrategy::Bare,
        &["config", "branch.master.rebase", "false"],
    );

    // Step 3: Create ~/.gitignore if it doesn't exist
    let gitignore = home.join(".gitignore");
    if !gitignore.exists() {
        eprintln!("nit: creating ~/.gitignore (blacklist strategy)...");
        fs::write(
            &gitignore,
            r#"# nit blacklist strategy: ignore everything, whitelist dotfiles
# New dotfiles (.foorc) show up as untracked — add them with nit add

# Ignore all top-level non-dot items (Downloads, Documents, Projects, ...)
/*

# Whitelist the dotfiles project hub
!dotfiles/

# Ignore known large/generated dotdirs
.cache/
.cargo/
.rustup/
.npm/
.local/share/nit/
.Trash/
"#,
        )?;
    }

    // Step 4: Determine machine name
    let fleet_toml_path = expand_tilde("~/dotfiles/fleet.toml");
    let machine_name = if local_toml_path.exists() {
        // Already bootstrapped — read existing identity
        let content = fs::read_to_string(&local_toml_path)?;
        let local: crate::config::LocalConfig = toml::from_str(&content)?;
        eprintln!("nit: using existing identity: {}", local.machine);
        local.machine
    } else {
        // Need to choose machine name
        select_machine_name(&fleet_toml_path)?
    };

    // Step 5: Generate local.toml
    fs::create_dir_all(&config_dir)?;
    if !local_toml_path.exists() {
        eprintln!("nit: generating {}...", local_toml_path.display());
        fs::write(
            &local_toml_path,
            format!(
                r#"# Generated by nit bootstrap
machine = "{}"
identity = "~/.config/nit/age-key.txt"

[git]
strategy = "bare"
"#,
                machine_name
            ),
        )?;
    }

    // Step 6: Generate age key if it doesn't exist
    let age_key_path = config_dir.join("age-key.txt");
    if !age_key_path.exists() {
        eprintln!("nit: generating age keypair...");
        generate_age_key(&age_key_path)?;
    }

    // Step 7: Run initial deploy (load config now that local.toml exists)
    eprintln!("nit: running initial deploy...");
    let config = crate::config::load_config()?;

    // Render templates
    let mappings = crate::template::discover_templates(&config);
    for mapping in &mappings {
        match crate::template::render_template(mapping, &config) {
            Ok(rendered) => {
                let target_str = mapping.target.to_string_lossy().to_string();
                let home_str = home.to_string_lossy().to_string();
                let rel = target_str
                    .strip_prefix(&home_str)
                    .unwrap_or(&target_str)
                    .trim_start_matches('/');

                // Prepend warning comment
                let with_comment =
                    if let Some(comment) = crate::template::warning_comment(&mapping.target) {
                        format!("{}\n{}", comment, rendered)
                    } else {
                        rendered.clone()
                    };

                // A machine being set up often has some of these files already: keep
                // what it holds, or leave it when that fails.
                let kept = crate::at_risk::read_target(&mapping.target).and_then(|target| {
                    let risk = crate::at_risk::AtRisk::find(
                        rel,
                        syncbase::read_sync_base(rel),
                        target,
                        with_comment.clone(),
                    );
                    risk.map_or(Ok(false), |r| r.keep().map(|()| true))
                });
                match kept {
                    Ok(true) => eprintln!(
                        "  \u{26a0} {} was there already: what it held is kept (`nit pick`)",
                        rel
                    ),
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!("  \u{2717} {}: {} — left as it was", rel, e);
                        continue;
                    }
                }
                if let Some(parent) = mapping.target.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&mapping.target, &with_comment)?;
                syncbase::write_sync_base(rel, &with_comment);
                eprintln!("  ✓ {}", rel);
            }
            Err(e) => {
                eprintln!("  ✗ {}: {}", mapping.rel_source.display(), e);
            }
        }
    }

    // Deploy secrets (bootstrap context: target shouldn't exist yet, so drift-check is a no-op;
    // pass false because if a drift is somehow there, the user should resolve before bootstrap proceeds)
    match crate::encrypt::deploy_secrets(&config, false) {
        Ok(results) => {
            for r in &results {
                match &r.status {
                    crate::encrypt::DeployStatus::Deployed => {
                        eprintln!("  ✓ secret: {}", r.tier);
                    }
                    crate::encrypt::DeployStatus::Refreshed { versions_back } => {
                        eprintln!(
                            "  ✓ secret: {} (stale copy {} commit(s) back, refreshed)",
                            r.tier, versions_back
                        );
                    }
                    crate::encrypt::DeployStatus::Skipped(reason) => {
                        eprintln!("  ⊘ secret: {} ({})", r.tier, reason);
                    }
                    crate::encrypt::DeployStatus::Error(e) => {
                        eprintln!("  ✗ secret: {} ({})", r.tier, e);
                    }
                    crate::encrypt::DeployStatus::DriftDetected {
                        target_bytes,
                        source_bytes,
                        classification,
                    } => {
                        eprintln!(
                            "  ⚠ secret: {} DRIFT (target {}B, source-decrypt {}B) — {}",
                            r.tier,
                            target_bytes,
                            source_bytes,
                            crate::encrypt::drift_guidance(classification, &r.target)
                        );
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("nit: secret deployment error: {}", e);
        }
    }

    // Apply permissions
    let perm_results = crate::permissions::apply_permissions(&config);
    let perm_set = perm_results
        .iter()
        .filter(|r| r.status == crate::permissions::PermissionStatus::Set)
        .count();
    if perm_set > 0 {
        eprintln!("  ✓ {} file permissions set", perm_set);
    }

    // Run triggers
    let mut trigger_state = crate::trigger::load_trigger_state();
    let log_dir = crate::syncbase::nit_data_dir().join("logs");
    let trigger_results = crate::trigger::run_applicable_triggers(
        &config,
        &mut trigger_state,
        &[],   // no drifted files on fresh bootstrap
        false, // not safe mode
        &log_dir,
    );
    crate::trigger::save_trigger_state(&trigger_state);
    for r in &trigger_results {
        match &r.status {
            crate::trigger::RunStatus::Success => {
                eprintln!("  ✓ trigger: {}", r.name);
            }
            crate::trigger::RunStatus::Failed(code) => {
                eprintln!("  ✗ trigger: {} (exit {})", r.name, code);
            }
            crate::trigger::RunStatus::Skipped(reason) => {
                eprintln!("  ⊘ trigger: {} ({})", r.name, reason);
            }
        }
    }

    eprintln!("\nnit: bootstrap complete for '{}'", machine_name);
    eprintln!("nit: run `nit status` to verify");

    Ok(())
}

/// Prompt the user to select a machine name from fleet.toml
/// Keep every file the checkout would replace with other content: its exact bytes, in
/// the folder `nit pick` reads (`syncbase::keep_replaced`). A copy that cannot be made
/// stops the bootstrap before anything is written.
fn keep_files_in_the_way(git_dir: &Path, home: &Path) -> Result<(), Box<dyn std::error::Error>> {
    // An index of its own, so a machine that already has one keeps its staging.
    let index = git_dir.join("nit-bootstrap.index");
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("--git-dir")
            .arg(git_dir)
            .arg("--work-tree")
            .arg(home)
            .args(args)
            .env("GIT_INDEX_FILE", &index)
            .current_dir(home)
            .output()
    };
    let found = (|| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let read = git(&["read-tree", "HEAD"])?;
        if !read.status.success() {
            return Err(String::from_utf8_lossy(&read.stderr)
                .trim()
                .to_string()
                .into());
        }
        // Compares contents, so a file equal to the repository's is not listed.
        let _ = git(&["update-index", "-q", "--refresh"])?;
        let out = git(&["diff-files", "--name-only", "-z", "--diff-filter=MT"])?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr)
                .trim()
                .to_string()
                .into());
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect())
    })();
    let _ = fs::remove_file(&index);

    for rel in found.map_err(|e| format!("cannot list the files already here: {e}"))? {
        let bytes = fs::read(home.join(&rel)).map_err(|e| format!("cannot read {rel}: {e}"))?;
        let diff = syncbase::diff_text("", &String::from_utf8_lossy(&bytes));
        syncbase::keep_replaced(&rel, &diff, Some(&bytes))
            .map_err(|e| format!("cannot keep your {rel}: {e}"))?;
        eprintln!(
            "  \u{26a0} {} was there already and differs: your version is kept in {}",
            rel,
            syncbase::replaced_dir().join(&rel).display()
        );
    }
    Ok(())
}

fn select_machine_name(fleet_path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    if !fleet_path.exists() {
        // No fleet.toml yet — use hostname as default
        let hostname = hostname::get()
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        eprintln!("nit: no fleet.toml found, using hostname: {}", hostname);
        return Ok(hostname);
    }

    let content = fs::read_to_string(fleet_path)?;
    let fleet: FleetConfig = toml::from_str(&content)?;

    if fleet.machines.is_empty() {
        return Err("fleet.toml has no machines defined".into());
    }

    // List available machines
    eprintln!("\nnit: available machines in fleet.toml:");
    let mut names: Vec<&String> = fleet.machines.keys().collect();
    names.sort();
    for (i, name) in names.iter().enumerate() {
        let config = &fleet.machines[*name];
        eprintln!("  {}: {} ({})", i + 1, name, config.role.join(", "));
    }

    // For non-interactive use (agents), use the hostname to auto-select
    let hostname = hostname::get()
        .map(|h| h.to_string_lossy().to_string())
        .unwrap_or_default();

    // Try exact match first
    if fleet.machines.contains_key(&hostname) {
        eprintln!("nit: auto-selected '{}' (matches hostname)", hostname);
        return Ok(hostname);
    }

    // Try case-insensitive or partial match
    for name in fleet.machines.keys() {
        if hostname.to_lowercase().contains(&name.to_lowercase())
            || name.to_lowercase().contains(&hostname.to_lowercase())
        {
            eprintln!(
                "nit: auto-selected '{}' (matches hostname '{}')",
                name, hostname
            );
            return Ok(name.clone());
        }
    }

    // Can't auto-select — print instructions and fail
    Err(format!(
        "cannot auto-select machine for hostname '{}'. Set machine name in ~/.config/nit/local.toml:\n  machine = \"<name>\"",
        hostname
    )
    .into())
}

/// Generate an age keypair and write to file
fn generate_age_key(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use age::secrecy::ExposeSecret;

    let key = age::x25519::Identity::generate();
    let pubkey = key.to_public().to_string();
    let secret = key.to_string();

    let content = format!(
        "# created: {}\n# public key: {}\n{}\n",
        chrono::Utc::now().to_rfc3339(),
        pubkey,
        secret.expose_secret()
    );

    fs::write(path, &content)?;
    fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;

    eprintln!("nit: age public key: {}", pubkey);
    eprintln!("nit: add this key to fleet.toml recipients, then run `nit rekey`");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    // ─── select_machine_name ────────────────────────────────────────

    #[test]
    fn test_select_machine_name_no_fleet_toml_falls_back_to_hostname() {
        let dir = TempDir::new().unwrap();
        let nonexistent = dir.path().join("missing.toml");
        let result = select_machine_name(&nonexistent).unwrap();
        // Should return SOMETHING (hostname) — exact value depends on system
        assert!(!result.is_empty());
    }

    #[test]
    fn test_select_machine_name_empty_fleet_errors() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fleet.toml");
        fs::write(
            &path,
            r#"[secrets]
source_dir = "~/dotfiles/secrets"
[secrets.tiers.tier-all]
recipients = []
target = "~/.secrets/tier-all.env"
[templates]
source_dir = "~/dotfiles/templates"
"#,
        )
        .unwrap();

        let err = select_machine_name(&path).unwrap_err();
        assert!(
            err.to_string().contains("no machines defined"),
            "expected 'no machines defined' error, got: {}",
            err
        );
    }

    #[test]
    fn test_select_machine_name_substring_match() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fleet.toml");
        // Use a machine name that's likely to substring-match the test runner's hostname.
        // The hostname() helper returns SOMETHING, so we make the machine name a substring
        // of common hostname patterns OR use the actual hostname.
        let hostname = hostname::get().unwrap().to_string_lossy().to_string();
        let machine = if hostname.is_empty() {
            "test-machine".to_string()
        } else {
            // Lowercase — case-insensitive match should hit
            hostname.to_lowercase()
        };
        let toml = format!(
            r#"[machines."{}"]
ssh_host = "{}"
os = "linux"
role = ["test"]

[secrets]
source_dir = "~/dotfiles/secrets"
[templates]
source_dir = "~/dotfiles/templates"
"#,
            machine, machine
        );
        fs::write(&path, toml).unwrap();

        let result = select_machine_name(&path).unwrap();
        assert_eq!(result.to_lowercase(), machine.to_lowercase());
    }

    #[test]
    fn test_select_machine_name_no_match_errors() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fleet.toml");
        // Machine name unlikely to substring-match any real hostname
        fs::write(
            &path,
            r#"[machines.zzz-very-unlikely-hostname-zzz]
ssh_host = "zzz"
os = "linux"
role = ["test"]

[secrets]
source_dir = "~/dotfiles/secrets"
[templates]
source_dir = "~/dotfiles/templates"
"#,
        )
        .unwrap();

        let err = select_machine_name(&path).unwrap_err();
        assert!(
            err.to_string().contains("cannot auto-select"),
            "expected 'cannot auto-select' error, got: {}",
            err
        );
    }

    // ─── generate_age_key ───────────────────────────────────────────

    #[test]
    fn test_generate_age_key_writes_file() {
        let dir = TempDir::new().unwrap();
        let key_path = dir.path().join("age-key.txt");

        generate_age_key(&key_path).unwrap();

        assert!(key_path.exists(), "key file must exist");
        let content = fs::read_to_string(&key_path).unwrap();
        assert!(content.contains("# created:"), "expected created timestamp");
        assert!(content.contains("# public key:"), "expected pubkey comment");
        assert!(
            content.contains("AGE-SECRET-KEY-"),
            "expected secret key marker"
        );
    }

    #[test]
    fn test_generate_age_key_permissions_0600() {
        let dir = TempDir::new().unwrap();
        let key_path = dir.path().join("age-key.txt");

        generate_age_key(&key_path).unwrap();

        let meta = fs::metadata(&key_path).unwrap();
        let mode = meta.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "age key file must be 0600 (owner-only)");
    }

    #[test]
    fn test_generate_age_key_unique_per_call() {
        let dir = TempDir::new().unwrap();
        let path1 = dir.path().join("k1.txt");
        let path2 = dir.path().join("k2.txt");

        generate_age_key(&path1).unwrap();
        generate_age_key(&path2).unwrap();

        let c1 = fs::read_to_string(&path1).unwrap();
        let c2 = fs::read_to_string(&path2).unwrap();
        // Extract the public key line from each
        let pk1 = c1.lines().find(|l| l.starts_with("# public key:")).unwrap();
        let pk2 = c2.lines().find(|l| l.starts_with("# public key:")).unwrap();
        assert_ne!(pk1, pk2, "two generated keys must have different pubkeys");
    }

    // ─── normalize_remote_url ──────────────────────────────────────

    #[test]
    fn https_github_with_dot_git_converted_to_ssh() {
        assert_eq!(
            normalize_remote_url("https://github.com/semikolon/dotfiles.git"),
            "git@github.com:semikolon/dotfiles.git"
        );
    }

    #[test]
    fn https_github_without_dot_git_converted_to_ssh() {
        assert_eq!(
            normalize_remote_url("https://github.com/semikolon/dotfiles"),
            "git@github.com:semikolon/dotfiles"
        );
    }

    #[test]
    fn https_github_subdir_path_preserved() {
        // The user/repo path is preserved verbatim — multiple slashes pass through
        assert_eq!(
            normalize_remote_url("https://github.com/org/sub/repo.git"),
            "git@github.com:org/sub/repo.git"
        );
    }

    #[test]
    fn ssh_github_unchanged() {
        let ssh = "git@github.com:semikolon/dotfiles.git";
        assert_eq!(normalize_remote_url(ssh), ssh);
    }

    #[test]
    fn https_gitlab_unchanged() {
        // Conservative: only github.com is normalized; other hosts left alone
        let url = "https://gitlab.com/example/repo.git";
        assert_eq!(normalize_remote_url(url), url);
    }

    #[test]
    fn https_self_hosted_github_unchanged() {
        // Enterprise/self-hosted GitHub gets a different prefix → not converted
        let url = "https://github.example.com/org/repo.git";
        assert_eq!(normalize_remote_url(url), url);
    }

    #[test]
    fn empty_url_unchanged() {
        assert_eq!(normalize_remote_url(""), "");
    }
}
