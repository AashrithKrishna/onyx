//! `cargo xtask release`: build, sign, verify, pack (DMG for a first install, zip for Sparkle),
//! sign the zip, write the appcast. It is a dry run unless `--publish` is given; only
//! `--publish` runs the outward steps (`gh release create`, pushing `gh-pages`).

use crate::version::Version;
use crate::{appcast, bundle, gate, keys, sign, sparkle, version};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const MIN_SYSTEM: &str = "15.5";

pub struct Preflight {
    pub tree_clean: bool,
    pub head: String,
    /// The commit `v<cargo_version>` points at, if that tag exists.
    pub tag_commit: Option<String>,
    pub cargo_version: Version,
    /// The tag name found at HEAD, if any.
    pub tag: Option<String>,
    pub identity: Option<String>,
    pub public_key: Option<String>,
    pub sparkle_key_ok: Result<(), String>,
    pub last_build: Option<u64>,
    pub gate: Result<(), Vec<String>>,
}

/// Everything wrong with this release. Without `publish`, the publish-only checks (tag and
/// gate) are left out; a dry run prints `problems(p, true)` as warnings and carries on.
pub fn problems(p: &Preflight, publish: bool) -> Vec<String> {
    let v = p.cargo_version;
    let mut out = Vec::new();
    if !p.tree_clean {
        out.push("the working tree is not clean".to_string());
    }
    if publish {
        match &p.tag_commit {
            None => out.push(format!("tag v{v} does not exist; create it at HEAD")),
            Some(c) if *c != p.head => {
                out.push(format!("tag v{v} points at {c}, not at HEAD ({})", p.head))
            }
            _ => {}
        }
        if let Some(t) = &p.tag
            && *t != format!("v{v}")
        {
            out.push(format!("the tag at HEAD is `{t}`, expected `v{v}`"));
        }
    }
    if p.identity.is_none() {
        out.push(format!(
            "no `{}` identity: the build would be ad hoc and an update would lose the user's permissions (run scripts/make-signing-identity.sh)",
            sign::IDENTITY
        ));
    }
    if p.public_key.is_none() {
        out.push(
            "no real Sparkle public key is committed (run scripts/make-update-key.sh)".to_string(),
        );
    } else if let Err(e) = &p.sparkle_key_ok {
        out.push(format!("Sparkle key: {e}"));
    }
    if let Some(last) = p.last_build
        && v.build_number() <= last
    {
        out.push(format!(
            "build number {} is not greater than {last}, the newest in the appcast",
            v.build_number()
        ));
    }
    if publish && let Err(reasons) = &p.gate {
        for r in reasons {
            out.push(format!("release gate: {r}"));
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Build,
    Verify,
    Dmg {
        out: PathBuf,
    },
    Zip {
        out: PathBuf,
    },
    SignUpdate {
        zip: PathBuf,
    },
    Appcast {
        out: PathBuf,
    },
    GhRelease {
        tag: String,
        assets: Vec<PathBuf>,
        notes: PathBuf,
    },
    PushPages {
        branch: &'static str,
    },
}

impl Step {
    pub fn outward(&self) -> bool {
        matches!(self, Step::GhRelease { .. } | Step::PushPages { .. })
    }
}

#[derive(Debug)]
pub struct Plan {
    pub steps: Vec<Step>,
}

/// Paths are relative to the repo root (`dist/...`). Outward steps exist only with `publish`.
pub fn plan(v: &Version, publish: bool) -> Plan {
    let dmg = PathBuf::from(format!("dist/Onyx-{v}.dmg"));
    let zip = PathBuf::from(format!("dist/Onyx-{v}.zip"));
    let mut steps = vec![
        Step::Build,
        Step::Verify,
        Step::Dmg { out: dmg.clone() },
        Step::Zip { out: zip.clone() },
        Step::SignUpdate { zip: zip.clone() },
        Step::Appcast {
            out: PathBuf::from("dist/appcast.xml"),
        },
    ];
    if publish {
        steps.push(Step::GhRelease {
            tag: format!("v{v}"),
            // The release carries only the DMG and the zip; dSYMs stay local.
            assets: vec![dmg, zip],
            notes: PathBuf::from("dist/notes.md"),
        });
        steps.push(Step::PushPages { branch: "gh-pages" });
    }
    Plan { steps }
}

/// Runs external commands; tests inject a fake.
pub trait Runner {
    fn run(&mut self, program: &str, args: &[String], cwd: &Path) -> Result<String>;
}

pub struct RealRunner;

impl Runner for RealRunner {
    fn run(&mut self, program: &str, args: &[String], cwd: &Path) -> Result<String> {
        println!("  $ {program} {}", args.join(" "));
        sign::tool(Command::new(program).current_dir(cwd).args(args))
    }
}

pub struct Ctx<'a> {
    pub root: PathBuf,
    pub version: Version,
    pub owner: String,
    pub repo: String,
    pub feed: String,
    pub xtask_exe: PathBuf,
    pub sign_update: PathBuf,
    pub notes_template: String,
    /// Dry run with no real public key yet: do not call `sign_update` (it reads the
    /// Keychain); the appcast carries a clearly marked placeholder signature instead.
    pub placeholder_signature: bool,
    pub runner: &'a mut dyn Runner,
}

/// Valid-looking (88 characters) but plainly not a signature.
pub const PLACEHOLDER_SIGNATURE: &str = concat!(
    "PLACEHOLDERNOTASIGNATURE",
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
);

fn s(p: &Path) -> String {
    p.display().to_string()
}

/// `sparkle:edSignature="..." length="..."` from `sign_update`; anything else is an error.
pub fn parse_sign_update(out: &str) -> Result<(String, u64)> {
    let field = |name: &str| {
        let needle = format!("{name}=\"");
        let start = out.find(&needle)? + needle.len();
        Some(out[start..start + out[start..].find('"')?].to_string())
    };
    let sig = field("sparkle:edSignature").context("sign_update printed no edSignature")?;
    let len: u64 = field("length")
        .context("sign_update printed no length")?
        .parse()
        .context("sign_update length is not a number")?;
    Ok((sig, len))
}

/// The release page text, from `docs/release-notes-template.md`.
pub fn render_notes(template: &str, v: &Version, repo_url: &str) -> String {
    template
        .replace("{version}", &v.to_string())
        .replace("{tag}", &format!("v{v}"))
        .replace("{repo_url}", repo_url)
}

fn read_old_appcast(ctx: &mut Ctx) -> Option<String> {
    for rev in ["gh-pages", "origin/gh-pages"] {
        let arg = format!("{rev}:appcast.xml");
        if let Ok(text) = ctx.runner.run("git", &["show".into(), arg], &ctx.root) {
            return Some(text);
        }
    }
    None
}

fn do_step(step: &Step, ctx: &mut Ctx, signed: &mut Option<(String, u64)>) -> Result<()> {
    let v = ctx.version;
    let dist = ctx.root.join("dist");
    let app = dist.join("Onyx.app");
    let root = ctx.root.clone();
    match step {
        Step::Build => {
            let exe = s(&ctx.xtask_exe);
            ctx.runner
                .run(&exe, &["bundle".into(), "--release".into()], &root)?;
        }
        Step::Verify => {
            let args = ["--verify", "--deep", "--strict", "--verbose=2"].map(String::from);
            let mut args = args.to_vec();
            args.push(s(&app));
            ctx.runner.run("codesign", &args, &root)?;
            // The signed app must be able to load its own updater (library validation).
            let exe = app.join("Contents/MacOS/onyx");
            ctx.runner
                .run(&s(&exe), &["--updater-check".to_string()], &root)?;
            // Apple Intelligence must be in, and weak: macOS 15 has no such framework, and a
            // strong link would stop Onyx from opening there.
            let libs = ctx.runner.run("otool", &["-L".into(), s(&exe)], &root)?;
            if !libs
                .lines()
                .any(|l| l.contains("/FoundationModels.framework/") && l.contains("weak"))
            {
                bail!(
                    "Apple Intelligence isn't linked weakly into {}",
                    exe.display()
                );
            }
        }
        Step::Dmg { out } => {
            let folder = dist.join("dmg");
            if folder.exists() {
                std::fs::remove_dir_all(&folder)?;
            }
            std::fs::create_dir_all(&folder)?;
            ctx.runner
                .run("ditto", &[s(&app), s(&folder.join("Onyx.app"))], &root)?;
            std::os::unix::fs::symlink("/Applications", folder.join("Applications"))?;
            let args = ["create", "-volname", "Onyx", "-srcfolder"].map(String::from);
            let mut args = args.to_vec();
            args.extend([
                s(&folder),
                "-fs".into(),
                "HFS+".into(),
                "-format".into(),
                "UDZO".into(),
                "-ov".into(),
                s(&root.join(out)),
            ]);
            ctx.runner.run("hdiutil", &args, &root)?;
        }
        Step::Zip { out } => {
            let out = root.join(out);
            let _ = std::fs::remove_file(&out);
            let args = ["-c", "-k", "--sequesterRsrc", "--keepParent"].map(String::from);
            let mut args = args.to_vec();
            args.extend([s(&app), s(&out)]);
            ctx.runner.run("ditto", &args, &root)?;
        }
        Step::SignUpdate { zip } => {
            if ctx.placeholder_signature {
                let length = std::fs::metadata(root.join(zip)).map_or(1, |m| m.len().max(1));
                println!(
                    "  (dry run, no update key yet: placeholder signature, Keychain untouched)"
                );
                *signed = Some((PLACEHOLDER_SIGNATURE.to_string(), length));
                return Ok(());
            }
            // No key argument: Sparkle's tool reads the private key from the login Keychain.
            let out = ctx
                .runner
                .run(&s(&ctx.sign_update.clone()), &[s(&root.join(zip))], &root)?;
            *signed = Some(parse_sign_update(&out)?);
        }
        Step::Appcast { out } => {
            let (sig, length) = signed
                .clone()
                .context("the zip was not signed before the appcast step")?;
            let date = ctx.runner.run(
                "date",
                &["-u".into(), "+%a, %d %b %Y %H:%M:%S +0000".into()],
                &root,
            )?;
            let (owner, repo) = (ctx.owner.clone(), ctx.repo.clone());
            let item = appcast::Item {
                version: v,
                build: v.build_number(),
                pub_date: date.trim().to_string(),
                min_system: MIN_SYSTEM.into(),
                url: format!(
                    "https://github.com/{owner}/{repo}/releases/download/v{v}/Onyx-{v}.zip"
                ),
                length,
                ed_signature: sig,
                notes_link: format!("https://github.com/{owner}/{repo}/releases/tag/v{v}"),
            };
            appcast::validate_item(&item, &owner, &repo)?;
            let old = read_old_appcast(ctx);
            let xml = appcast::add_item(old.as_deref(), item, &ctx.feed)?;
            std::fs::create_dir_all(&dist)?;
            std::fs::write(root.join(out), xml)?;
            let repo_url = format!("https://github.com/{owner}/{repo}");
            std::fs::write(
                dist.join("notes.md"),
                render_notes(&ctx.notes_template, &v, &repo_url),
            )?;
        }
        Step::GhRelease { tag, assets, notes } => {
            let mut args: Vec<String> = ["release", "create", tag, "--title"]
                .map(String::from)
                .to_vec();
            args.push(format!("Onyx {v}"));
            args.extend(["--notes-file".into(), s(&root.join(notes))]);
            args.extend(assets.iter().map(|a| s(&root.join(a))));
            ctx.runner.run("gh", &args, &root)?;
        }
        Step::PushPages { branch } => {
            let pages = dist.join("pages");
            let git = |ctx: &mut Ctx, a: &[&str]| {
                ctx.runner.run(
                    "git",
                    &a.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                    &root,
                )
            };
            if pages.exists() {
                git(ctx, &["worktree", "remove", "--force", &s(&pages)])?;
            }
            if git(ctx, &["rev-parse", "--verify", branch]).is_ok() {
                git(ctx, &["worktree", "add", &s(&pages), branch])?;
            } else {
                git(
                    ctx,
                    &["worktree", "add", "--orphan", "-b", branch, &s(&pages)],
                )?;
            }
            std::fs::create_dir_all(&pages)?;
            std::fs::write(pages.join(".nojekyll"), "")?;
            std::fs::copy(dist.join("appcast.xml"), pages.join("appcast.xml"))?;
            // The themes store's catalogue (`themes/index.json` and its files) is served from here too.
            let themes = pages.join("themes");
            std::fs::create_dir_all(&themes)?;
            for f in std::fs::read_dir(root.join("store/themes"))? {
                let f = f?.path();
                if f.is_file() {
                    std::fs::copy(&f, themes.join(f.file_name().unwrap()))?;
                }
            }
            let in_pages = |ctx: &mut Ctx, a: &[&str]| {
                ctx.runner.run(
                    "git",
                    &a.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                    &pages,
                )
            };
            in_pages(ctx, &["add", "-A"])?;
            in_pages(ctx, &["commit", "-m", &format!("appcast: Onyx {v}")])?;
            in_pages(ctx, &["push", "origin", branch])?;
        }
    }
    Ok(())
}

/// Runs the steps in order and stops at the first failure.
pub fn run(plan: &Plan, ctx: &mut Ctx) -> Result<()> {
    let mut signed = None;
    for (i, step) in plan.steps.iter().enumerate() {
        let mark = if step.outward() { " (outward)" } else { "" };
        println!("[{}/{}] {step:?}{mark}", i + 1, plan.steps.len());
        do_step(step, ctx, &mut signed).with_context(|| format!("step {step:?} failed"))?;
    }
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    Ok(
        sign::tool(Command::new("git").current_dir(root).args(args))?
            .trim()
            .to_string(),
    )
}

fn gather(root: &Path, v: &Version, publish: bool) -> Result<Preflight> {
    let head = git(root, &["rev-parse", "HEAD"])?;
    let tag_name = format!("v{v}");
    let tag_commit = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{tag_name}^{{commit}}"),
        ],
    )
    .ok();
    let tag = git(root, &["tag", "--points-at", "HEAD"])
        .ok()
        .and_then(|t| {
            let names: Vec<&str> = t.lines().collect();
            names
                .iter()
                .find(|n| **n == tag_name)
                .or(names.first())
                .map(|n| n.to_string())
        });
    let public_key = keys::public_key(root).ok();
    let sparkle_key_ok = if !publish {
        // `generate_keys -p` reads the Keychain, which can prompt; a dry run never does that.
        Err("not checked in a dry run (`cargo xtask keys check` does it)".to_string())
    } else {
        sparkle::fetch(&root.join("target/sparkle"))
            .and_then(|r| {
                let out =
                    sign::tool(Command::new(sparkle::tool_path(&r, "generate_keys")).arg("-p"))?;
                keys::check(&keys::key_file(root), &out)
            })
            .map_err(|e| e.to_string())
    };
    let last_build = ["gh-pages", "origin/gh-pages"]
        .iter()
        .find_map(|r| git(root, &["show", &format!("{r}:appcast.xml")]).ok())
        .and_then(|x| appcast::builds(&x).into_iter().max());
    Ok(Preflight {
        tree_clean: git(root, &["status", "--porcelain"])?.is_empty(),
        head: head.clone(),
        tag_commit,
        cargo_version: *v,
        tag,
        identity: sign::find_identity(None).ok().flatten(),
        public_key,
        sparkle_key_ok,
        last_build,
        gate: gate::check(root, &head),
    })
}

fn test_feed(root: &Path, url: &str, as_version: Option<Version>) -> Result<()> {
    let v = as_version.map_or_else(|| version::workspace_version(root), Ok)?;
    let out = root.join("dist/test-feed");
    std::fs::create_dir_all(&out)?;
    let opts = bundle::Opts {
        test_feed: Some(url.to_string()),
        version: as_version,
    };
    let app = bundle::bundle_with(true, &out, &opts)?;
    let zip = out.join(format!("Onyx-{v}.zip"));
    let _ = std::fs::remove_file(&zip);
    sign::tool(
        Command::new("ditto")
            .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
            .arg(&app)
            .arg(&zip),
    )?;
    let sparkle_root = sparkle::fetch(&root.join("target/sparkle"))?;
    let signed =
        sign::tool(Command::new(sparkle::tool_path(&sparkle_root, "sign_update")).arg(&zip))?;
    let (sig, length) = parse_sign_update(&signed)?;
    let base = url.rsplit_once('/').map_or(url, |(b, _)| b);
    let item = appcast::Item {
        version: v,
        build: v.build_number(),
        pub_date: "Mon, 01 Jan 2026 00:00:00 +0000".into(),
        min_system: MIN_SYSTEM.into(),
        url: format!("{base}/Onyx-{v}.zip"),
        length,
        ed_signature: sig,
        notes_link: format!("{base}/"),
    };
    std::fs::write(out.join("appcast.xml"), appcast::add_item(None, item, url)?)?;
    println!(
        "test feed written to {}; serve it with: python3 -m http.server -d dist/test-feed 8000",
        out.display()
    );
    Ok(())
}

/// `cargo xtask release [--publish] [--no-gate <reason>] [--test-feed <url> [--as-version x.y.z]]`.
pub fn cli(args: &[String]) -> Result<()> {
    let publish = args.iter().any(|a| a == "--publish");
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let root = bundle::root();
    if let Some(url) = value("--test-feed") {
        if publish {
            bail!("--test-feed builds a throwaway bundle and cannot be combined with --publish");
        }
        let as_version = value("--as-version")
            .map(|s| Version::parse(&s))
            .transpose()?;
        return test_feed(&root, &url, as_version);
    }
    let v = version::workspace_version(&root)?;
    let remote = git(&root, &["remote", "get-url", "origin"])?;
    let (owner, repo, feed) = appcast::pages_url(&remote)?;
    let mut pre = gather(&root, &v, publish)?;
    // The owner's rule: the gate runs when a release touches swiping, the sidebar, page
    // loading, rendering or memory. Other releases skip it, and say why.
    if let Some(reason) = value("--no-gate") {
        if reason.trim().is_empty() || reason.starts_with("--") {
            bail!("--no-gate needs a reason, e.g. --no-gate \"only the updater changed\"");
        }
        println!("release gate skipped: {reason}");
        pre.gate = Ok(());
    }
    let found = problems(&pre, true);
    if publish {
        if !found.is_empty() {
            bail!(
                "refusing to publish Onyx {v}:\n  - {}",
                found.join("\n  - ")
            );
        }
    } else {
        println!("dry run: nothing is published. Pass --publish to release.");
        for w in &found {
            println!("warning: {w}");
        }
    }
    let plan = plan(&v, publish);
    println!("plan for Onyx {v} (build {}):", v.build_number());
    let sparkle_root = sparkle::fetch(&root.join("target/sparkle"))?;
    let template = std::fs::read_to_string(root.join("docs/release-notes-template.md"))
        .context("reading docs/release-notes-template.md")?;
    let mut runner = RealRunner;
    let mut ctx = Ctx {
        root: root.clone(),
        version: v,
        owner,
        repo,
        feed,
        xtask_exe: std::env::current_exe()?,
        sign_update: sparkle::tool_path(&sparkle_root, "sign_update"),
        notes_template: template,
        placeholder_signature: !publish && pre.public_key.is_none(),
        runner: &mut runner,
    };
    run(&plan, &mut ctx)?;
    println!("done. Artifacts are under {}/dist", root.display());
    if !publish {
        println!("dry run complete: dist/Onyx-{v}.dmg, dist/Onyx-{v}.zip, dist/appcast.xml");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIG: &str =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/ABCDEFGHIJKLMNOPQRSTUV==";

    fn good() -> Preflight {
        Preflight {
            tree_clean: true,
            head: "abc".into(),
            tag_commit: Some("abc".into()),
            cargo_version: Version::parse("1.0.0").unwrap(),
            tag: Some("v1.0.0".into()),
            identity: Some("Onyx Signing".into()),
            public_key: Some("k".into()),
            sparkle_key_ok: Ok(()),
            last_build: Some(900_000),
            gate: Ok(()),
        }
    }

    #[test]
    fn problems_lists_every_failure_once() {
        assert!(problems(&good(), true).is_empty());
        let cases: Vec<(Preflight, &str)> = vec![
            (
                Preflight {
                    tree_clean: false,
                    ..good()
                },
                "not clean",
            ),
            (
                Preflight {
                    tag_commit: Some("zzz".into()),
                    ..good()
                },
                "not at HEAD",
            ),
            (
                Preflight {
                    tag_commit: None,
                    ..good()
                },
                "does not exist",
            ),
            (
                Preflight {
                    tag: Some("v9".into()),
                    ..good()
                },
                "expected `v1.0.0`",
            ),
            (
                Preflight {
                    identity: None,
                    ..good()
                },
                "identity",
            ),
            (
                Preflight {
                    public_key: None,
                    ..good()
                },
                "public key",
            ),
            (
                Preflight {
                    sparkle_key_ok: Err("differs".into()),
                    ..good()
                },
                "Sparkle key: differs",
            ),
            (
                Preflight {
                    last_build: Some(1_000_000),
                    ..good()
                },
                "not greater",
            ),
            (
                Preflight {
                    gate: Err(vec!["stale".into()]),
                    ..good()
                },
                "release gate: stale",
            ),
        ];
        for (p, want) in cases {
            let got = problems(&p, true);
            assert_eq!(got.len(), 1, "{want}: {got:?}");
            assert!(got[0].contains(want), "{want}: {got:?}");
        }
    }

    #[test]
    fn dry_run_downgrades_publish_only_problems_to_warnings() {
        let p = Preflight {
            tag_commit: None,
            gate: Err(vec!["x".into()]),
            ..good()
        };
        assert!(
            problems(&p, false).is_empty(),
            "tag and gate only block --publish"
        );
        assert_eq!(
            problems(&p, true).len(),
            2,
            "but a dry run still prints them"
        );
    }

    #[test]
    fn plan_has_no_outward_steps_without_publish() {
        let v = Version::parse("1.0.0").unwrap();
        assert!(plan(&v, false).steps.iter().all(|s| !s.outward()));
        assert_eq!(
            plan(&v, true).steps.iter().filter(|s| s.outward()).count(),
            2
        );
    }

    #[test]
    fn plan_order_is_build_verify_dmg_zip_sign_appcast_then_publish() {
        let v = Version::parse("1.0.0").unwrap();
        let names: Vec<String> = plan(&v, true)
            .steps
            .iter()
            .map(|s| {
                format!("{s:?}")
                    .split([' ', '{'])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                "Build",
                "Verify",
                "Dmg",
                "Zip",
                "SignUpdate",
                "Appcast",
                "GhRelease",
                "PushPages"
            ]
        );
    }

    #[test]
    fn sign_update_output_is_parsed_and_garbage_is_an_error() {
        let out = format!("sparkle:edSignature=\"{SIG}\" length=\"4242\"\n");
        assert_eq!(parse_sign_update(&out).unwrap(), (SIG.to_string(), 4242));
        for bad in [
            "",
            "oops",
            "sparkle:edSignature=\"x\"",
            "sparkle:edSignature=\"x\" length=\"n\"",
        ] {
            assert!(parse_sign_update(bad).is_err(), "{bad}");
        }
    }

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        fail_on: Option<&'static str>,
    }

    impl Runner for Fake {
        fn run(&mut self, program: &str, args: &[String], _cwd: &Path) -> Result<String> {
            let line = format!("{program} {}", args.join(" "));
            self.calls.push(line.clone());
            if self.fail_on.is_some_and(|f| line.contains(f)) {
                bail!("fake failure");
            }
            Ok(match program {
                "sign_update" => format!("sparkle:edSignature=\"{SIG}\" length=\"4242\""),
                "otool" => "\t/System/Library/Frameworks/FoundationModels.framework/Versions/A/FoundationModels (compatibility version 1.0.0, current version 1.0.0, weak)\n".into(),
                "date" => "Sat, 05 Dec 2026 12:00:00 +0000\n".into(),
                "git" if args.first().is_some_and(|a| a == "show") => bail!("no gh-pages yet"),
                _ => String::new(),
            })
        }
    }

    fn ctx<'a>(dir: &Path, runner: &'a mut Fake) -> Ctx<'a> {
        Ctx {
            root: dir.to_path_buf(),
            version: Version::parse("1.0.0").unwrap(),
            owner: "o".into(),
            repo: "r".into(),
            feed: "https://o.github.io/r/appcast.xml".into(),
            xtask_exe: "xtask".into(),
            sign_update: "sign_update".into(),
            notes_template: "Onyx {version} {tag} {repo_url}".into(),
            placeholder_signature: false,
            runner,
        }
    }

    #[test]
    fn appcast_step_uses_validated_https_enclosure() {
        let d = tempfile::tempdir().unwrap();
        let mut fake = Fake::default();
        let v = Version::parse("1.0.0").unwrap();
        run(&plan(&v, false), &mut ctx(d.path(), &mut fake)).unwrap();
        let xml = std::fs::read_to_string(d.path().join("dist/appcast.xml")).unwrap();
        assert!(
            xml.contains("url=\"https://github.com/o/r/releases/download/v1.0.0/Onyx-1.0.0.zip\"")
        );
        assert!(
            !fake
                .calls
                .iter()
                .any(|c| c.starts_with("gh ") || c.contains("push"))
        );
        assert!(
            std::fs::read_to_string(d.path().join("dist/notes.md"))
                .unwrap()
                .contains("v1.0.0")
        );
    }

    #[test]
    fn dry_run_without_key_never_calls_sign_update() {
        assert_eq!(PLACEHOLDER_SIGNATURE.len(), 88);
        let d = tempfile::tempdir().unwrap();
        let mut fake = Fake::default();
        let v = Version::parse("1.0.0").unwrap();
        let mut c = ctx(d.path(), &mut fake);
        c.placeholder_signature = true;
        run(&plan(&v, false), &mut c).unwrap();
        assert!(!fake.calls.iter().any(|c| c.starts_with("sign_update")));
        let xml = std::fs::read_to_string(d.path().join("dist/appcast.xml")).unwrap();
        assert!(xml.contains("PLACEHOLDER"));
    }

    #[test]
    fn test_feed_is_refused_with_publish() {
        let e = cli(&[
            "--publish".into(),
            "--test-feed".into(),
            "http://127.0.0.1:8000/appcast.xml".into(),
        ])
        .unwrap_err();
        assert!(e.to_string().contains("cannot be combined"));
    }

    #[test]
    fn run_stops_at_first_failing_step_and_leaves_no_partial_publish() {
        let d = tempfile::tempdir().unwrap();
        let mut fake = Fake {
            fail_on: Some("-c -k"),
            ..Fake::default()
        };
        let v = Version::parse("1.0.0").unwrap();
        assert!(run(&plan(&v, true), &mut ctx(d.path(), &mut fake)).is_err());
        assert!(fake.calls.last().unwrap().starts_with("ditto -c -k"));
        assert!(
            !fake
                .calls
                .iter()
                .any(|c| c.starts_with("gh ") || c.starts_with("git push"))
        );
    }

    #[test]
    fn release_body_links_install_note_and_source_tag() {
        let t =
            std::fs::read_to_string(bundle::root().join("docs/release-notes-template.md")).unwrap();
        let body = render_notes(
            &t,
            &Version::parse("1.0.0").unwrap(),
            "https://github.com/o/r",
        );
        assert!(body.contains("docs/INSTALL.md"));
        assert!(body.contains("https://github.com/o/r/tree/v1.0.0"));
        assert!(body.contains("GPL-3.0-or-later"));
        assert!(!body.contains('{'));
    }

    #[test]
    fn install_note_mentions_open_anyway_and_xattr() {
        let t = std::fs::read_to_string(bundle::root().join("docs/INSTALL.md")).unwrap();
        assert!(t.contains("Open Anyway"));
        assert!(t.contains("xattr -dr com.apple.quarantine /Applications/Onyx.app"));
    }

    #[test]
    fn release_assets_contain_no_dsym() {
        let v = Version::parse("1.0.0").unwrap();
        for s in plan(&v, true).steps {
            if let Step::GhRelease { assets, .. } = s {
                assert_eq!(assets.len(), 2);
                assert!(assets.iter().all(|a| {
                    let n = a.to_string_lossy().to_lowercase();
                    !n.contains("dsym") && (n.ends_with(".dmg") || n.ends_with(".zip"))
                }));
            }
        }
    }
}
