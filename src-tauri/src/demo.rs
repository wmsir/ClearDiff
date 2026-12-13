use std::path::Path;

use cleardiff_core::{clean_display_path, CoreResult};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemoPathsDto {
    pub folder_left: String,
    pub folder_right: String,
    pub text_left: String,
    pub text_right: String,
    pub merge_left: String,
    pub merge_base: String,
    pub merge_right: String,
    pub merge_output: String,
    pub table_left: String,
    pub table_right: String,
    pub hex_left: String,
    pub hex_right: String,
    pub image_left: String,
    pub image_right: String,
    pub git_repo: String,
}

fn run_demo_git(dir: &Path, args: &[&str]) -> bool {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

fn ensure_demo_git_repo(repo_dir: &Path) {
    if repo_dir.join(".git").exists() && run_demo_git(repo_dir, &["rev-parse", "--verify", "HEAD"])
    {
        return;
    }
    if repo_dir.join(".git").exists() {
        let _ = std::fs::remove_dir_all(repo_dir.join(".git"));
    }
    if std::fs::create_dir_all(repo_dir).is_err() {
        return;
    }
    if !run_demo_git(repo_dir, &["init"]) {
        return;
    }
    let _ = run_demo_git(repo_dir, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    let _ = run_demo_git(repo_dir, &["config", "user.name", "ClearDiff Demo"]);
    let _ = run_demo_git(repo_dir, &["config", "user.email", "demo@cleardiff.local"]);
    let _ = run_demo_git(repo_dir, &["config", "core.autocrlf", "false"]);
    let _ = run_demo_git(repo_dir, &["config", "commit.gpgsign", "false"]);
    let _ = run_demo_git(repo_dir, &["config", "tag.gpgsign", "false"]);

    let _ = write_if_missing(
        &repo_dir.join("README.md"),
        b"# ClearDiff Git Demo\n\nVersion: 1.0.0\nModules: Folder, Text, 3-Way Merge, Table, Hex, Picture\n",
    );
    let _ = write_if_missing(
        &repo_dir.join("src/router.ts"),
        b"export type Route = 'home' | 'folder' | 'text' | 'merge';\n\nexport function resolveRoute(name: string): Route {\n  if (name === 'folder' || name === 'text' || name === 'merge') return name;\n  return 'home';\n}\n",
    );
    let _ = write_if_missing(
        &repo_dir.join("config/release.json"),
        b"{\n  \"version\": \"1.0.0\",\n  \"channel\": \"stable\",\n  \"gitCompare\": false\n}\n",
    );
    if !run_demo_git(repo_dir, &["add", "."])
        || !run_demo_git(repo_dir, &["commit", "-m", "chore: initial v1.0.0 release"])
    {
        let _ = std::fs::remove_dir_all(repo_dir.join(".git"));
        return;
    }
    let _ = run_demo_git(repo_dir, &["tag", "v1.0.0"]);

    if !run_demo_git(repo_dir, &["checkout", "-b", "feature/v1.0.1"]) {
        return;
    }
    let _ = std::fs::write(
        repo_dir.join("README.md"),
        b"# ClearDiff Git Demo\n\nVersion: 1.0.1\nModules: Folder, Text, 3-Way Merge, Table, Hex, Picture, Git Compare\nHighlights: Branch/Commit diff, Clipboard compare, Duplicate finder\n",
    );
    let _ = std::fs::write(
        repo_dir.join("src/router.ts"),
        b"export type Route = 'home' | 'folder' | 'text' | 'merge' | 'git';\n\nexport function resolveRoute(name: string): Route {\n  if (name === 'folder' || name === 'text' || name === 'merge' || name === 'git') {\n    return name;\n  }\n  return 'home';\n}\n",
    );
    let _ = std::fs::write(
        repo_dir.join("src/git_compare.ts"),
        b"export interface GitDiffSummary {\n  leftRef: string;\n  rightRef: string;\n  changedFiles: number;\n}\n\nexport function formatRefPair(left: string, right: string): string {\n  return `${left}..${right}`;\n}\n",
    );
    let _ = std::fs::write(
        repo_dir.join("config/release.json"),
        b"{\n  \"version\": \"1.0.1\",\n  \"channel\": \"stable\",\n  \"gitCompare\": true,\n  \"duplicateFinder\": true\n}\n",
    );
    let _ = run_demo_git(repo_dir, &["add", "."]);
    let _ = run_demo_git(
        repo_dir,
        &[
            "commit",
            "-m",
            "feat: add Git branch compare and duplicate finder",
        ],
    );

    // Leave a light working-tree edit so HEAD vs WORKING_TREE also shows a live diff.
    let _ = std::fs::write(
        repo_dir.join("README.md"),
        b"# ClearDiff Git Demo\n\nVersion: 1.0.1\nModules: Folder, Text, 3-Way Merge, Table, Hex, Picture, Git Compare\nHighlights: Branch/Commit diff, Clipboard compare, Duplicate finder\nStatus: Working tree preview ready\n",
    );
}

fn write_if_missing(path: &Path, bytes: &[u8]) -> CoreResult<()> {
    if !path.is_file() {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

fn generate_demo_images(left_path: &Path, right_path: &Path) -> CoreResult<()> {
    if left_path.is_file() && right_path.is_file() {
        return Ok(());
    }
    let w = 320u32;
    let h = 200u32;
    let mut left_img = RgbaImage::new(w, h);
    let mut right_img = RgbaImage::new(w, h);

    for y in 0..h {
        for x in 0..w {
            let bg = Rgba([
                (28 + (x * 40 / w)) as u8,
                (34 + (y * 46 / h)) as u8,
                (58 + ((x + y) * 60 / (w + h))) as u8,
                255,
            ]);
            left_img.put_pixel(x, y, bg);
            right_img.put_pixel(x, y, bg);

            // Header bar (same)
            if y < 32 {
                let hdr = Rgba([38, 46, 68, 255]);
                left_img.put_pixel(x, y, hdr);
                right_img.put_pixel(x, y, hdr);
            }
            // Left card (same)
            if (20..140).contains(&x) && (52..170).contains(&y) {
                let card = Rgba([52, 92, 198, 255]);
                left_img.put_pixel(x, y, card);
                right_img.put_pixel(x, y, card);
            }
            // Right card (different accent color & slightly shifted button)
            if (170..296).contains(&x) && (52..170).contains(&y) {
                left_img.put_pixel(x, y, Rgba([56, 148, 108, 255]));
                right_img.put_pixel(x, y, Rgba([220, 74, 88, 255]));
            }
            // Accent circle on right only
            let dx = x as i32 - 235;
            let dy = y as i32 - 110;
            if dx * dx + dy * dy <= 24 * 24 {
                right_img.put_pixel(x, y, Rgba([250, 204, 21, 255]));
            }
        }
    }

    if let Some(p) = left_path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let _ = left_img.save(left_path);
    let _ = right_img.save(right_path);
    Ok(())
}

/// Ensures realistic commercial demo files exist under `<workspace_dir>/demo/` for 1-click testing.
pub fn ensure_demo_workspace(workspace_dir: &Path) -> CoreResult<DemoPathsDto> {
    let root = workspace_dir.join("demo");
    let folder_left = root.join("release-v1.0");
    let folder_right = root.join("release-v1.1");

    // 1. Demo Folders
    write_if_missing(
        &folder_left.join("README.md"),
        b"# ClearDiff Demo Release v1.0\n\nCore modules stable.\n",
    )?;
    write_if_missing(
        &folder_right.join("README.md"),
        b"# ClearDiff Demo Release v1.1\n\nCore modules stable.\nAdded HarmonyOS PC & 3-Way Merge.\n",
    )?;
    write_if_missing(
        &folder_left.join("config/app.toml"),
        b"[server]\nhost = \"0.0.0.0\"\nport = 8080\nworkers = 4\ntimeout_ms = 3000\n",
    )?;
    write_if_missing(
        &folder_right.join("config/app.toml"),
        b"[server]\nhost = \"0.0.0.0\"\nport = 9090\nworkers = 8\ntimeout_ms = 5000\ntls = true\n",
    )?;
    write_if_missing(
        &folder_left.join("src/common.ts"),
        b"export const APP_NAME = 'ClearDiff';\nexport const MAX_RETRIES = 3;\n",
    )?;
    write_if_missing(
        &folder_right.join("src/common.ts"),
        b"export const APP_NAME = 'ClearDiff';\nexport const MAX_RETRIES = 3;\n",
    )?;
    write_if_missing(
        &folder_left.join("src/legacy_adapter.ts"),
        b"// Deprecated legacy v1 adapter\nexport function connectLegacy() { return true; }\n",
    )?;
    write_if_missing(
        &folder_right.join("src/harmony_bridge.ts"),
        b"// New HarmonyOS 5 PC Bridge\nexport function connectHarmony() { return 'harmonyos-pc'; }\n",
    )?;

    // 2. Demo Text Compare
    let text_left = root.join("text/service_v1.ts");
    let text_right = root.join("text/service_v2.ts");
    write_if_missing(
        &text_left,
        r#"// Payment Gateway Service v1.0
export interface ChargeRequest {
  orderId: string;
  amountCents: number;
  currency: 'CNY' | 'USD';
}

export async function processPayment(req: ChargeRequest): Promise<boolean> {
  const timeoutMs = 3000;
  console.log('Charging order:', req.orderId);
  if (req.amountCents <= 0) {
    throw new Error('Invalid amount');
  }
  const endpoint = 'https://api.v1.fwpt.cn/pay';
  const res = await fetch(endpoint, {
    method: 'POST',
    body: JSON.stringify(req),
  });
  return res.ok;
}
"#
        .as_bytes(),
    )?;
    write_if_missing(
        &text_right,
        r#"// Payment Gateway Service v2.0 (Idempotent + Audit)
export interface ChargeRequest {
  orderId: string;
  amountCents: number;
  currency: 'CNY' | 'USD' | 'EUR';
  idempotencyKey: string;
}

export async function processPayment(req: ChargeRequest): Promise<boolean> {
  const timeoutMs = 5000;
  console.info('[Audit] Charging order:', req.orderId, req.idempotencyKey);
  if (req.amountCents <= 0) {
    throw new Error('Amount must be positive');
  }
  const endpoint = 'https://api.v2.fwpt.cn/pay/charge';
  const res = await fetch(endpoint, {
    method: 'POST',
    headers: { 'X-Idempotency-Key': req.idempotencyKey },
    body: JSON.stringify(req),
  });
  return res.status === 200 || res.status === 201;
}
"#
        .as_bytes(),
    )?;

    // 3. Demo 3-Way Merge
    let merge_base = root.join("merge/config.base.json");
    let merge_left = root.join("merge/config.left.json");
    let merge_right = root.join("merge/config.right.json");
    let merge_output = root.join("merge/config.merged.json");
    write_if_missing(
        &merge_base,
        r#"{
  "service": "order-engine",
  "port": 8080,
  "maxConnections": 100,
  "cache": {
    "enabled": true,
    "ttlSeconds": 60
  },
  "logLevel": "info"
}
"#
        .as_bytes(),
    )?;
    write_if_missing(
        &merge_left,
        r#"{
  "service": "order-engine-cn",
  "port": 8080,
  "maxConnections": 250,
  "cache": {
    "enabled": true,
    "ttlSeconds": 60
  },
  "logLevel": "info"
}
"#
        .as_bytes(),
    )?;
    write_if_missing(
        &merge_right,
        r#"{
  "service": "order-engine",
  "port": 8080,
  "maxConnections": 500,
  "cache": {
    "enabled": true,
    "ttlSeconds": 180
  },
  "logLevel": "warn"
}
"#
        .as_bytes(),
    )?;

    // 4. Demo Table Compare
    let table_left = root.join("table/pricing_q3.csv");
    let table_right = root.join("table/pricing_q4.csv");
    write_if_missing(
        &table_left,
        "SKU,Product,Category,Price,Stock,Region\n\
         CD-101,ClearDiff Standard,Desktop,199.00,500,CN\n\
         CD-102,ClearDiff Pro,Desktop,399.00,320,Global\n\
         CD-103,Pacer Enterprise,Database,899.00,120,CN\n\
         CD-104,Legacy Sync CLI,Tools,99.00,40,CN\n\
         CD-105,XyNote Pro,Productivity,129.00,980,Global\n"
            .as_bytes(),
    )?;
    write_if_missing(
        &table_right,
        "SKU,Product,Category,Price,Stock,Region\n\
         CD-102,ClearDiff Pro,Desktop,399.00,450,Global\n\
         CD-101,ClearDiff Standard,Desktop,199.00,500,CN\n\
         CD-103,Pacer Enterprise,Database,949.00,180,Global\n\
         CD-105,XyNote Pro,Productivity,129.00,1200,Global\n\
         CD-106,ClearDiff HarmonyOS PC,Desktop,299.00,600,CN\n"
            .as_bytes(),
    )?;

    // 5. Demo Hex Compare
    let hex_left = root.join("hex/firmware_v1.bin");
    let hex_right = root.join("hex/firmware_v2.bin");
    let mut b1 = Vec::new();
    b1.extend_from_slice(b"CDIFF\x00\x01\x00HEADER_V1_2026\x00\x00");
    for i in 0u8..=220 {
        b1.push(i.wrapping_mul(3).wrapping_add(7));
    }
    b1.extend_from_slice(b"\xDE\xAD\xBE\xEFEND_OF_IMAGE");

    let mut b2 = b1.clone();
    b2[6] = 0x02;
    b2[16] = b'2';
    b2[48] = 0xFF;
    b2[49] = 0xFE;
    b2[96] = 0x42;
    b2.extend_from_slice(b"_SIGNED_OK");
    write_if_missing(&hex_left, &b1)?;
    write_if_missing(&hex_right, &b2)?;

    // 6. Demo Images
    let image_left = root.join("images/ui_before.png");
    let image_right = root.join("images/ui_after.png");
    generate_demo_images(&image_left, &image_right)?;

    // 7. Demo Git Repository
    let git_repo = root.join("git-repo");
    ensure_demo_git_repo(&git_repo);

    Ok(DemoPathsDto {
        folder_left: clean_display_path(&folder_left),
        folder_right: clean_display_path(&folder_right),
        text_left: clean_display_path(&text_left),
        text_right: clean_display_path(&text_right),
        merge_left: clean_display_path(&merge_left),
        merge_base: clean_display_path(&merge_base),
        merge_right: clean_display_path(&merge_right),
        merge_output: clean_display_path(&merge_output),
        table_left: clean_display_path(&table_left),
        table_right: clean_display_path(&table_right),
        hex_left: clean_display_path(&hex_left),
        hex_right: clean_display_path(&hex_right),
        image_left: clean_display_path(&image_left),
        image_right: clean_display_path(&image_right),
        git_repo: clean_display_path(&git_repo),
    })
}
