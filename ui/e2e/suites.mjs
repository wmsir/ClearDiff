import fs from 'node:fs';
import path from 'node:path';
import { assertNoHorizontalOverflow, createCleanPage } from './browser.mjs';

function assert(condition, message) {
  if (!condition) {
    throw new Error(`Assertion failed: ${message}`);
  }
}

async function maybeCaptureDesktopScreenshot(page, viewport, fileName) {
  const dir = process.env.CLEARDIFF_E2E_SCREENSHOT_DIR?.trim();
  if (!dir || viewport.width !== 1280 || viewport.height !== 800) return;
  fs.mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: path.join(dir, fileName), fullPage: false });
}

/**
 * Clicks the Home tab (or brand button) to return to HomeView.
 */
async function goHome(page) {
  await page.locator('.wb-brand').click();
  await page.locator('.home-layout').waitFor({ state: 'visible' });
}

/**
 * Launches a built-in demo directly from HomeView's session card grid by card index.
 * Card order in HomeView.vue SESSION_CARDS (v1.9.0 — 12 cards):
 * 0: folderCompare, 1: folderSync, 2: folderMerge, 3: textCompare, 4: textEdit,
 * 5: textMerge, 6: patchApply, 7: tableCompare, 8: hexCompare, 9: pictureCompare,
 * 10: registryCompare, 11: gitCompare
 */
const HOME_CARD_INDEX = {
  folderCompare: 0,
  folderSync: 1,
  folderMerge: 2,
  textCompare: 3,
  textEdit: 4,
  textMerge: 5,
  patchApply: 6,
  tableCompare: 7,
  hexCompare: 8,
  pictureCompare: 9,
  registryCompare: 10,
  gitCompare: 11,
};

async function launchHomeDemo(page, kind) {
  await goHome(page);
  const idx = HOME_CARD_INDEX[kind];
  assert(typeof idx === 'number', `Unknown demo kind: ${kind}`);
  const card = page.locator('.session-grid .session-card').nth(idx);
  await card.waitFor({ state: 'visible' });
  await card.locator('.sc-demo-btn').click();
}

/**
 * Opens a mode via the topbar "More Modes" popover (works consistently across both
 * 1280x800 desktop and 900x700 narrow viewports).
 */
async function openModeFromMoreMenu(page, itemTextRegex) {
  const trigger = page.locator('.wb-tools-trigger');
  await trigger.waitFor({ state: 'visible' });
  await trigger.click();
  const popover = page.locator('.wb-tools-popover');
  await popover.waitFor({ state: 'visible' });
  const item = popover.locator('.wb-tools-item').filter({ hasText: itemTextRegex }).first();
  await item.waitFor({ state: 'visible' });
  await item.click();
  await popover.waitFor({ state: 'hidden' });
}

/**
 * Runs a command via Command Palette (Ctrl+K) matching the given query text.
 */
async function runPaletteCommand(page, searchText) {
  await page.keyboard.press('Control+k');
  const dialog = page.locator('.modal-card[role="dialog"]');
  await dialog.waitFor({ state: 'visible' });
  const input = dialog.locator('input.input');
  await input.fill(searchText);
  const firstItem = dialog.locator('.cmd-item').first();
  await firstItem.waitFor({ state: 'visible' });
  await firstItem.click();
  await dialog.waitFor({ state: 'hidden' });
}

// ---------------------------------------------------------------------------
// Scenario 1: Home Workbench
// ---------------------------------------------------------------------------
async function scenarioHomeWorkbench({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    // Verify Quick Start card
    const qsCard = page.locator('.quick-start-card');
    await qsCard.waitFor({ state: 'visible' });
    const stepCount = await qsCard.locator('.qs-step').count();
    assert(stepCount === 3, `Expected 3 Quick Start steps, got ${stepCount}`);

    // Verify Saved Workspaces / Saved Sessions / Recent Sessions sidebar
    const sidebar = page.locator('.home-sidebar');
    await sidebar.waitFor({ state: 'visible' });
    const sectionCount = await sidebar.locator('.hs-section').count();
    assert(sectionCount >= 3, `Expected >= 3 sidebar sections, got ${sectionCount}`);
    const cardCount = await page.locator('.session-grid .session-card').count();
    assert(cardCount === 12, `Expected 12 session cards on Home, got ${cardCount}`);
    // v1.13.0: Updated format hints (.parquet on Table card, .mp4/.webm on Picture card)
    const tblHintText = await page.locator('[data-testid="card-formats-tableCompare"]').innerText();
    assert(tblHintText.includes('.parquet'), `Table card format hints should include .parquet (got "${tblHintText}")`);
    const picHintText = await page.locator('[data-testid="card-formats-pictureCompare"]').innerText();
    assert(picHintText.includes('.mp4') && picHintText.includes('.webm'), `Picture card format hints should include .mp4/.webm (got "${picHintText}")`);
    await session.assertHealthy('Home Workbench initial');

    // Launch Folder Compare Demo from Home
    await launchHomeDemo(page, 'folderCompare');
    const fcRows = page.locator('.fc-table tbody tr.fc-row');
    await fcRows.first().waitFor({ state: 'visible' });
    const fcCount = await fcRows.count();
    assert(fcCount >= 5, `Expected >= 5 folder demo rows, got ${fcCount}`);
    await session.assertHealthy('Home -> Folder Compare Demo');

    // Return Home and launch Text Compare Demo
    await launchHomeDemo(page, 'textCompare');
    const tdRows = page.locator('.td-row');
    await tdRows.first().waitFor({ state: 'visible' });
    const tdCount = await tdRows.count();
    assert(tdCount >= 10, `Expected >= 10 text demo rows, got ${tdCount}`);
    await session.assertHealthy('Home -> Text Compare Demo');

    // v1.12.0: Dual-Session Split Workbench toggle (with Folder + Text tabs open)
    const splitToggleBtn = page.locator('[data-testid="btn-toggle-split-workbench"]');
    await splitToggleBtn.waitFor({ state: 'visible' });
    await splitToggleBtn.click();
    const splitBar = page.locator('[data-testid="split-workbench-bar"]');
    await splitBar.waitFor({ state: 'visible' });
    await page.locator('[data-testid="split-pane-primary"]').waitFor({ state: 'visible' });
    await page.locator('[data-testid="split-pane-secondary"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Home Workbench v1.12.0 Dual-Session Split Workbench active');
    await splitBar.locator('[data-testid="btn-split-swap"]').click();
    await page.waitForTimeout(80);
    await session.assertHealthy('Home Workbench v1.12.0 Split Workbench swapped');
    await splitBar.locator('[data-testid="btn-split-close"]').click();
    await splitBar.waitFor({ state: 'hidden' });

    // v1.13.0: Compare Two Open Tabs modal (swap, target mode badge & launch fresh compare tab)
    const compareTwoBtn = page.locator('[data-testid="btn-compare-two-tabs"]');
    await compareTwoBtn.waitFor({ state: 'visible' });
    await compareTwoBtn.click();
    const compareTwoModal = page.locator('[data-testid="compare-two-tabs-modal"]');
    await compareTwoModal.waitFor({ state: 'visible' });
    await compareTwoModal.locator('[data-testid="select-compare-tab-a"]').waitFor({ state: 'visible' });
    await compareTwoModal.locator('[data-testid="select-compare-tab-b"]').waitFor({ state: 'visible' });
    await compareTwoModal.locator('[data-testid="compare-tabs-target-kind"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Home Workbench v1.13.0 Compare Two Open Tabs modal');
    await compareTwoModal.locator('[data-testid="btn-compare-tabs-swap"]').click();
    await page.waitForTimeout(60);
    const tabCountBeforeCompareTwo = await page.locator('.wb-tab').count();
    await compareTwoModal.locator('[data-testid="btn-compare-tabs-confirm"]').click();
    await compareTwoModal.waitFor({ state: 'hidden' });
    assert(
      (await page.locator('.wb-tab').count()) === tabCountBeforeCompareTwo + 1,
      'Compare Two Open Tabs should launch a new comparison tab',
    );
    await session.assertHealthy('Home Workbench v1.13.0 Compare Two Tabs launched');

    // v1.9.0: Launch Registry Compare Demo from HomeView -> verify clean render & zero header clipping
    await launchHomeDemo(page, 'registryCompare');
    const regView = page.locator('.session-view:visible[data-testid="registry-compare-view"]');
    await regView.waitFor({ state: 'visible' });
    await regView.locator('[data-testid="reg-stats-bar"]').waitFor({ state: 'visible' });
    const regRows = regView.locator('[data-testid="reg-value-table"] tbody tr.reg-row');
    await regRows.first().waitFor({ state: 'visible' });
    assert((await regRows.count()) >= 5, `Expected >= 5 registry demo rows, got ${await regRows.count()}`);
    await session.assertHealthy('Home -> Registry Compare Demo');

    // v1.9.0: Launch Text Edit Demo from HomeView -> verify single-pane editor renders cleanly
    await launchHomeDemo(page, 'textEdit');
    const singleWorkspace = page.locator('.session-view:visible [data-testid="single-file-editor-workspace"]');
    await singleWorkspace.waitFor({ state: 'visible' });
    const singleTa = singleWorkspace.locator('[data-testid="single-file-textarea"]');
    await singleTa.waitFor({ state: 'visible' });
    assert((await singleTa.inputValue()).length > 20, 'Text Edit demo should load editable text content');
    await session.assertHealthy('Home -> Text Edit Demo');

    // Return Home and verify Recent Comparisons sidebar recorded all 4 launched demos (incl. textEdit!)
    await goHome(page);
    const recentItems = await page.locator('.home-sidebar .hs-section').nth(2).locator('.hs-item').count();
    assert(recentItems >= 4, `Expected >= 4 recent comparison items recorded, got ${recentItems}`);
    await session.assertHealthy('Home Workbench after demos');
  } finally {
    await session.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 2: Folder Compare
// ---------------------------------------------------------------------------
async function scenarioFolderCompare({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    await launchHomeDemo(page, 'folderCompare');
    const rows = page.locator('.fc-table tbody tr.fc-row');
    await rows.first().waitFor({ state: 'visible' });
    const allCount = await rows.count();
    assert(allCount >= 6, `Expected >= 6 rows in Folder Compare demo, got ${allCount}`);
    await session.assertHealthy('Folder Compare loaded');

    // Filter pills: Diff / Left Only / Right Only / All
    const toolbar = page.locator('.session-view:visible .session-toolbar');
    const diffPill = toolbar.locator('button.btn.sm', { hasText: /仅差异|Diffs/i }).first();
    await diffPill.click();
    await page.waitForTimeout(100);
    const diffCount = await rows.count();
    assert(diffCount > 0 && diffCount < allCount, `Diff filter should narrow rows (all=${allCount}, diff=${diffCount})`);

    const leftOnlyPill = toolbar.locator('button.btn.sm', { hasText: /仅左侧|Left Only/i }).first();
    await leftOnlyPill.click();
    await page.waitForTimeout(100);
    const leftOnlyCount = await rows.count();
    assert(leftOnlyCount > 0 && leftOnlyCount < allCount, `Left Only filter should isolate left-only items (got ${leftOnlyCount})`);
    const leftOnlyText = await page.locator('.fc-table tbody').innerText();
    assert(leftOnlyText.includes('legacy_adapter.ts'), 'Left Only filter should display legacy_adapter.ts');

    const rightOnlyPill = toolbar.locator('button.btn.sm', { hasText: /仅右侧|Right Only/i }).first();
    await rightOnlyPill.click();
    await page.waitForTimeout(100);
    const rightOnlyCount = await rows.count();
    assert(rightOnlyCount > 0 && rightOnlyCount < allCount, `Right Only filter should isolate right-only items (got ${rightOnlyCount})`);
    const rightOnlyText = await page.locator('.fc-table tbody').innerText();
    assert(rightOnlyText.includes('harmony_bridge.ts'), 'Right Only filter should display harmony_bridge.ts');

    const allPill = toolbar.locator('button.btn.sm', { hasText: /^全部$|^All$/i }).first();
    await allPill.click();
    await page.waitForTimeout(100);
    assert((await rows.count()) === allCount, 'All filter should restore original row count');

    // Live search filter
    const searchInput = page.locator('.fc-search-input');
    await searchInput.fill('app.toml');
    await page.waitForTimeout(220);
    const searchCount = await rows.count();
    assert(searchCount > 0 && searchCount < allCount, `Search for "app.toml" should narrow rows (got ${searchCount})`);
    const searchedText = await page.locator('.fc-table tbody').innerText();
    assert(searchedText.includes('app.toml'), 'Filtered table should contain app.toml');
    await page.locator('.fc-search-clear').click();
    await page.waitForTimeout(150);
    assert((await rows.count()) === allCount, 'Clearing search should restore all rows');

    // Open & close Filter Presets / Attribute Filter popover
    const presetsBtn = page.locator('.fc-mask-group button.btn.sm').first();
    await presetsBtn.click();
    const presetsPopover = page.locator('.fc-presets-popover');
    await presetsPopover.waitFor({ state: 'visible' });
    assert(await presetsPopover.locator('.fc-attr-filter-grid').isVisible(), 'Attribute filter inputs should be visible');
    await session.assertHealthy('Folder Compare filter presets popover');
    await page.keyboard.press('Escape');
    await presetsPopover.waitFor({ state: 'hidden' });

    // v1.10.0 + v1.13.0: Open FolderRulesPopover & toggle xattr/ADS + .gitignore rule
    const fcRulesBtn = page.locator('.session-view:visible [data-testid="btn-fc-rules-panel"]');
    await fcRulesBtn.waitFor({ state: 'visible' });
    await fcRulesBtn.click();
    const fcRulesPopover = page.locator('.session-view:visible [data-testid="fc-rules-popover"]');
    await fcRulesPopover.waitFor({ state: 'visible' });
    const xattrChk = fcRulesPopover.locator('[data-testid="chk-fc-compare-xattr"]');
    await xattrChk.waitFor({ state: 'visible' });
    await xattrChk.check();
    assert(await xattrChk.isChecked(), 'FolderRulesPopover xattr/ADS checkbox should check');
    const gitignoreChk = fcRulesPopover.locator('[data-testid="chk-fc-respect-gitignore"]');
    await gitignoreChk.waitFor({ state: 'visible' });
    await gitignoreChk.check();
    assert(await gitignoreChk.isChecked(), 'FolderRulesPopover .gitignore checkbox should check');
    await session.assertHealthy('Folder Compare Rules (xattr/ADS + .gitignore) popover');
    await gitignoreChk.uncheck();
    await xattrChk.uncheck();
    await fcRulesBtn.click();
    await fcRulesPopover.waitFor({ state: 'hidden' });

    // v1.13.0: Verify Folder Diff Markdown & JSON Summary copy buttons are visible & enabled
    const copyMdBtn = page.locator('.session-view:visible [data-testid="btn-fc-copy-md"]');
    const copyJsonBtn = page.locator('.session-view:visible [data-testid="btn-fc-copy-json"]');
    await copyMdBtn.waitFor({ state: 'visible' });
    await copyJsonBtn.waitFor({ state: 'visible' });
    assert((await copyMdBtn.isDisabled()) === false, 'Copy Markdown Summary button should be enabled');
    assert((await copyJsonBtn.isDisabled()) === false, 'Copy JSON Summary button should be enabled');

    // v1.13.0: Batch Visual Image Regression Gallery Modal
    const galleryBtn = page.locator('.session-view:visible [data-testid="btn-fc-image-gallery"]');
    await galleryBtn.waitFor({ state: 'visible' });
    await galleryBtn.click();
    const galleryModal = page.locator('[data-testid="image-gallery-modal"]');
    await galleryModal.waitFor({ state: 'visible' });
    await galleryModal.locator('[data-testid="gallery-summary-cards"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Compare v1.13.0 Image Gallery Modal');
    await galleryModal.locator('[data-testid="filter-gallery-different"]').click();
    await page.waitForTimeout(50);
    await galleryModal.locator('[data-testid="filter-gallery-all"]').click();
    await page.waitForTimeout(50);
    await galleryModal.locator('[data-testid="btn-gallery-close"]').click();
    await galleryModal.waitFor({ state: 'hidden' });

    // v1.7.0: Open & close MTP Portable Devices popover
    const mtpBtn = page.locator('.session-view:visible [data-testid="btn-mtp-devices"]');
    await mtpBtn.waitFor({ state: 'visible' });
    await mtpBtn.click();
    const mtpPopover = page.locator('.session-view:visible [data-testid="mtp-devices-popover"]');
    await mtpPopover.waitFor({ state: 'visible' });
    await mtpPopover.locator('[data-testid="btn-mtp-refresh"]').click();
    await page.waitForTimeout(80);
    await session.assertHealthy('Folder Compare MTP portable devices popover');
    await mtpBtn.click();
    await mtpPopover.waitFor({ state: 'hidden' });

    // Open & close Batch Rename modal cleanly via file row context menu
    const readmeRow = page.locator('tr.fc-row[data-rel="README.md"]');
    await readmeRow.waitFor({ state: 'visible' });
    await readmeRow.click({ button: 'right' });
    const ctxMenu = page.locator('.fc-ctx-menu');
    await ctxMenu.waitFor({ state: 'visible' });
    const batchRenameBtn = ctxMenu.locator('.fc-ctx-item', { hasText: /批量重命名|Batch Rename/i }).first();
    await batchRenameBtn.click();
    const batchDialog = page.locator('.fc-modal-overlay[role="dialog"]');
    await batchDialog.waitFor({ state: 'visible' });
    assert(await batchDialog.locator('.fc-br-form').isVisible(), 'Batch Rename form should be visible');
    await session.assertHealthy('Folder Compare Batch Rename modal');
    await batchDialog.locator('.fc-modal-foot button.btn', { hasText: /取消|Cancel/i }).click();
    await batchDialog.waitFor({ state: 'hidden' });
    await session.assertHealthy('Folder Compare after closing modals');

    // v1.11.0: Folder Insights Modal (Duplicates / Size Breakdown / Largest Files)
    const insightsBtn = page.locator('.session-view:visible [data-testid="btn-fc-insights"]');
    await insightsBtn.waitFor({ state: 'visible' });
    await insightsBtn.click();
    const insightsModal = page.locator('[data-testid="folder-insights-modal"]');
    await insightsModal.waitFor({ state: 'visible' });
    await insightsModal.locator('[data-testid="fi-pane-duplicates"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Insights Modal (Duplicates tab)');
    await insightsModal.locator('[data-testid="tab-fi-breakdown"]').click();
    await insightsModal.locator('[data-testid="fi-pane-breakdown"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Insights Modal (Size Breakdown tab)');
    await insightsModal.locator('[data-testid="tab-fi-largest"]').click();
    await insightsModal.locator('[data-testid="fi-pane-largest"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Insights Modal (Largest Files tab)');
    await insightsModal.locator('[data-testid="btn-fi-close"]').click();
    await insightsModal.waitFor({ state: 'hidden' });

    // v1.11.0: Batch Script Modal (Templates, Dry-Run default, Execution logs & close)
    const batchScriptBtn = page.locator('.session-view:visible [data-testid="btn-fc-batch-script"]');
    await batchScriptBtn.waitFor({ state: 'visible' });
    await batchScriptBtn.click();
    const batchScriptModal = page.locator('[data-testid="batch-script-modal"]');
    await batchScriptModal.waitFor({ state: 'visible' });
    const dryRunChk = batchScriptModal.locator('[data-testid="chk-batch-dry-run"]');
    assert(await dryRunChk.isChecked(), 'Batch Script Modal Dry-Run toggle should default to checked');
    await batchScriptModal.locator('[data-testid="btn-bs-tpl-folder-html"]').click();
    const bsScriptVal = await batchScriptModal.locator('[data-testid="textarea-batch-script"]').inputValue();
    assert(bsScriptVal.includes('folder-diff-report.html'), 'Batch Script template should populate textarea');
    await batchScriptModal.locator('[data-testid="btn-batch-run"]').click();
    await batchScriptModal.locator('[data-testid="bs-status-pill"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Batch Script Modal after Dry-Run');
    await batchScriptModal.locator('[data-testid="btn-bs-close"]').click();
    await batchScriptModal.waitFor({ state: 'hidden' });

    // v1.12.0: Checksum Manifest Modal (Generate SHA-256 -> Send to Verify -> Verify table)
    const cmBtn = page.locator('.session-view:visible [data-testid="btn-fc-checksum-manifest"]');
    await cmBtn.waitFor({ state: 'visible' });
    await cmBtn.click();
    const cmModal = page.locator('[data-testid="checksum-manifest-modal"]');
    await cmModal.waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Compare v1.12.0 Checksum Manifest Modal (initial)');
    await cmModal.locator('[data-testid="btn-cm-generate"]').click();
    await cmModal.locator('[data-testid="textarea-cm-generated"]').waitFor({ state: 'visible' });
    const generatedManifest = await cmModal.locator('[data-testid="textarea-cm-generated"]').inputValue();
    assert(generatedManifest.trim().length > 20, 'Generated SHA-256 manifest should contain file hashes');
    await session.assertHealthy('Folder Compare v1.12.0 Checksum Manifest Modal (Generated)');
    await cmModal.locator('[data-testid="btn-cm-send-to-verify"]').click();
    await cmModal.locator('[data-testid="cm-pane-verify"]').waitFor({ state: 'visible' });
    await cmModal.locator('[data-testid="btn-cm-verify"]').click();
    await cmModal.locator('[data-testid="cm-verify-table"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Compare v1.12.0 Checksum Manifest Modal (Verified)');
    await cmModal.locator('[data-testid="btn-cm-close"]').click();
    await cmModal.waitFor({ state: 'hidden' });

    // v1.8.0 + v1.11.0 + v1.12.0: Folder Sync backupDir, Stateful 2-Way DB, Win Attrs, Speed/Concurrency & Realtime Sync Bar
    await launchHomeDemo(page, 'folderSync');
    const syncBackupInput = page.locator('.session-view:visible [data-testid="sync-backup-dir-input"]');
    await syncBackupInput.waitFor({ state: 'visible' });
    await syncBackupInput.fill('/tmp/cleardiff-sync-backup');
    assert(
      (await syncBackupInput.inputValue()) === '/tmp/cleardiff-sync-backup',
      'Folder Sync backupDir input should retain entered path',
    );
    const syncPermChk = page.locator('.session-view:visible [data-testid="chk-sync-permissions"]');
    await syncPermChk.waitFor({ state: 'visible' });
    await syncPermChk.check();
    assert(await syncPermChk.isChecked(), 'Folder Sync permissions checkbox should check');
    await syncPermChk.uncheck();
    const syncVerifyChk = page.locator('.session-view:visible [data-testid="chk-sync-verify-copy"]');
    await syncVerifyChk.waitFor({ state: 'visible' });
    await syncVerifyChk.check();
    assert(await syncVerifyChk.isChecked(), 'Folder Sync SHA-256 verify-after-copy checkbox should check');
    await syncVerifyChk.uncheck();

    // v1.12.0: Stateful Sync DB, Win Attrs, Speed Limit, Concurrency & Realtime Sync Bar
    const statefulChk = page.locator('.session-view:visible [data-testid="chk-sync-stateful-db"]');
    await statefulChk.waitFor({ state: 'visible' });
    await statefulChk.check();
    assert(await statefulChk.isChecked(), 'Stateful 2-Way DB checkbox should check');
    await statefulChk.uncheck();

    const winAttrsChk = page.locator('.session-view:visible [data-testid="chk-sync-win-attrs"]');
    await winAttrsChk.waitFor({ state: 'visible' });
    await winAttrsChk.check();
    assert(await winAttrsChk.isChecked(), 'Sync Win Attributes checkbox should check');
    await winAttrsChk.uncheck();

    const maxMbpsInput = page.locator('.session-view:visible [data-testid="input-sync-max-mbps"]');
    await maxMbpsInput.fill('25');
    await maxMbpsInput.dispatchEvent('change');
    const parallelSelect = page.locator('.session-view:visible [data-testid="select-sync-parallel"]');
    await parallelSelect.selectOption('4');

    // v1.13.0: Zero-Data-Loss Sync Conflict Policy selector
    const conflictPolicySel = page.locator('.session-view:visible [data-testid="select-sync-conflict-policy"]');
    await conflictPolicySel.waitFor({ state: 'visible' });
    const policyOpts = await conflictPolicySel.locator('option').evaluateAll((els) => els.map((o) => o.value));
    for (const expectedPol of ['skip', 'keepNewer', 'keepLarger', 'renameBoth']) {
      assert(policyOpts.includes(expectedPol), `Sync conflict policy missing "${expectedPol}"`);
    }
    await conflictPolicySel.selectOption('renameBoth');
    await page.waitForTimeout(60);
    await session.assertHealthy('Folder Sync v1.13.0 Conflict Policy renameBoth');
    await conflictPolicySel.selectOption('skip');

    const rtBar = page.locator('.session-view:visible [data-testid="realtime-sync-bar"]');
    await rtBar.waitFor({ state: 'visible' });
    const schedSelect = rtBar.locator('[data-testid="select-sync-schedule"]');
    await schedSelect.selectOption('60');
    await rtBar.locator('[data-testid="rt-sync-countdown"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Folder Sync v1.12.0 Stateful Sync & Realtime Sync Bar');
    await schedSelect.selectOption('0');
    await maxMbpsInput.fill('');
    await session.assertHealthy('Folder Sync v1.11.0+v1.12.0 controls bar');
  } finally {
    await session.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 3: Text Compare
// ---------------------------------------------------------------------------
async function scenarioTextCompare({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    await launchHomeDemo(page, 'textCompare');
    const tdRows = page.locator('.td-row');
    await tdRows.first().waitFor({ state: 'visible' });
    const rowCount = await tdRows.count();
    assert(rowCount >= 10, `Expected >= 10 side-by-side diff rows, got ${rowCount}`);
    const diffRowCount = await page.locator('.td-row.k-changed, .td-row.k-leftOnly, .td-row.k-rightOnly').count();
    assert(diffRowCount > 0, 'Text Compare demo should display differing lines');
    await session.assertHealthy('Text Compare loaded');

    // Next / Prev Diff navigation
    const toolbar = page.locator('.session-view:visible .session-toolbar');
    const nextDiffBtn = toolbar.locator('button.btn.sm', { hasText: /下一差异|Next Diff/i }).first();
    const prevDiffBtn = toolbar.locator('button.btn.sm', { hasText: /上一差异|Prev Diff/i }).first();
    await nextDiffBtn.click();
    await page.waitForTimeout(80);
    const activeAfterFirst = await page.locator('.td-row.active').first().getAttribute('data-row');
    assert(activeAfterFirst !== null, 'Next Diff should highlight an active row');

    await nextDiffBtn.click();
    await page.waitForTimeout(80);
    const activeAfterSecond = await page.locator('.td-row.active').first().getAttribute('data-row');
    assert(
      activeAfterSecond !== null && activeAfterSecond !== activeAfterFirst,
      `Second Next Diff click should advance active row (${activeAfterFirst} -> ${activeAfterSecond})`,
    );

    await prevDiffBtn.click();
    await page.waitForTimeout(80);
    const activeAfterPrev = await page.locator('.td-row.active').first().getAttribute('data-row');
    assert(
      activeAfterPrev === activeAfterFirst,
      `Prev Diff should navigate back (${activeAfterPrev} === ${activeAfterFirst})`,
    );

    // Rules drawer: toggle Ignore Case & Ignore Whitespace
    const rulesBtn = toolbar.locator('button.btn.sm', { hasText: /比较规则|Rules/i }).first();
    await rulesBtn.click();
    const rulesBar = page.locator('.rules-bar').first();
    await rulesBar.waitFor({ state: 'visible' });

    const ignoreCaseCheckbox = rulesBar
      .locator('label.rule-check', { hasText: /忽略大小写|Ignore Case/i })
      .first()
      .locator('input[type="checkbox"]');
    await ignoreCaseCheckbox.check();
    assert(await ignoreCaseCheckbox.isChecked(), 'Ignore Case checkbox should toggle on');

    const wsSelect = rulesBar.locator('label.rule-select', { hasText: /空白|Whitespace/i }).locator('select');
    await wsSelect.selectOption('ignoreAll');
    assert((await wsSelect.inputValue()) === 'ignoreAll', 'Whitespace selector should switch to ignoreAll');
    await page.waitForTimeout(120);

    // v1.8.0: Diff algorithm selector includes Histogram
    const algoSelect = rulesBar.locator('[data-testid="select-diff-algorithm"]');
    await algoSelect.waitFor({ state: 'visible' });
    const algoOpts = await algoSelect.locator('option').evaluateAll((els) => els.map((o) => o.value));
    assert(algoOpts.includes('histogram'), `Expected histogram algorithm option, got ${algoOpts.join(', ')}`);
    await algoSelect.selectOption('histogram');
    assert((await algoSelect.inputValue()) === 'histogram', 'Algorithm selector should switch to histogram');
    await page.waitForTimeout(120);
    await algoSelect.selectOption('myers');

    await wsSelect.selectOption('exact');
    await ignoreCaseCheckbox.uncheck();

    // v1.11.0: Grammar importance toggles & Code Structure Preset inside rules bar
    const ignoreStringsChk = rulesBar.locator('[data-testid="chk-ignore-strings"]');
    const ignoreKeywordsChk = rulesBar.locator('[data-testid="chk-ignore-keywords"]');
    const ignoreIdentifiersChk = rulesBar.locator('[data-testid="chk-ignore-identifiers"]');
    const codePresetBtn = rulesBar.locator('[data-testid="btn-code-structure-preset"]');
    await ignoreStringsChk.waitFor({ state: 'visible' });
    await ignoreKeywordsChk.waitFor({ state: 'visible' });
    await ignoreIdentifiersChk.waitFor({ state: 'visible' });
    await codePresetBtn.click();
    await page.waitForTimeout(80);
    assert((await codePresetBtn.getAttribute('aria-pressed')) === 'true', 'Code Structure Preset should activate');
    await session.assertHealthy('Text Compare rules drawer + v1.11.0 Grammar Importance & Preset');
    await codePresetBtn.click();
    await page.waitForTimeout(80);
    assert((await codePresetBtn.getAttribute('aria-pressed')) === 'false', 'Code Structure Preset should deactivate');

    await rulesBtn.click();
    await rulesBar.waitFor({ state: 'hidden' });

    // v1.11.0: Side-by-Side Markdown Rendered Diff Preview toggle
    const mdPreviewBtn = page.locator('.session-view:visible [data-testid="btn-markdown-preview"]');
    await mdPreviewBtn.waitFor({ state: 'visible' });
    await mdPreviewBtn.click();
    const mdPreview = page.locator('.session-view:visible [data-testid="markdown-diff-preview"]');
    await mdPreview.waitFor({ state: 'visible' });
    await mdPreview.locator('[data-testid="md-pane-left"]').waitFor({ state: 'visible' });
    await mdPreview.locator('[data-testid="md-pane-right"]').waitFor({ state: 'visible' });
    await mdPreview.locator('[data-testid="btn-md-diffs-only"]').click();
    await page.waitForTimeout(60);
    await session.assertHealthy('Text Compare Markdown Diff Preview active');
    await mdPreview.locator('[data-testid="btn-md-preview-close"]').click();
    await mdPreview.waitFor({ state: 'hidden' });

    // v1.8.0: Replacement Equivalence Rules popover (add & remove rule)
    const replBtn = page.locator('.session-view:visible [data-testid="btn-replacements-menu"]');
    await replBtn.waitFor({ state: 'visible' });
    await replBtn.click();
    const replPopover = page.locator('.session-view:visible [data-testid="replacements-popover"]');
    await replPopover.waitFor({ state: 'visible' });
    await replPopover.locator('[data-testid="replacement-left-input"]').fill('oldToken');
    await replPopover.locator('[data-testid="replacement-right-input"]').fill('newToken');
    await replPopover.locator('[data-testid="btn-add-replacement"]').click();
    const removeReplBtn = replPopover.locator('[data-testid="btn-remove-replacement-0"]');
    await removeReplBtn.waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Replacements popover');
    await removeReplBtn.click();
    await page.waitForTimeout(60);
    await replBtn.click();
    await replPopover.waitFor({ state: 'hidden' });

    // Format / Sort dropdown
    const formatBtn = page.locator('.format-dropdown > button').first();
    await formatBtn.click();
    const formatPopover = page.locator('.format-popover');
    await formatPopover.waitFor({ state: 'visible' });
    const formatItems = await formatPopover.locator('.format-item').count();
    assert(formatItems >= 8, `Expected >= 8 format/sort transforms, got ${formatItems}`);
    await session.assertHealthy('Text Compare format dropdown');
    await formatBtn.click();
    await formatPopover.waitFor({ state: 'hidden' });

    // v1.9.0: Toggle Line Details ruler (Char + Hex modes) & 2-Way Merge Output drawer
    const ldToggleBtn = page.locator('.session-view:visible [data-testid="btn-line-details-toggle"]');
    await ldToggleBtn.waitFor({ state: 'visible' });
    const ldPanel = page.locator('.session-view:visible [data-testid="line-detail-panel"]');
    if (!(await ldPanel.isVisible())) {
      await ldToggleBtn.click();
    }
    await ldPanel.waitFor({ state: 'visible' });
    await page.waitForTimeout(100);
    await ldPanel.locator('[data-testid="ld-char-ruler"]').waitFor({ state: 'visible' });
    await ldPanel.locator('[data-testid="btn-ld-mode-hex"]').click();
    await ldPanel.locator('[data-testid="ld-hex-ruler"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Line Details ruler (Hex)');
    await ldPanel.locator('[data-testid="btn-ld-mode-char"]').click();
    await ldToggleBtn.click();
    await ldPanel.waitFor({ state: 'hidden' });
    await ldToggleBtn.click();
    await ldPanel.waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Line Details ruler toggled');

    const twmToggleBtn = page.locator('.session-view:visible [data-testid="btn-two-way-merge"]');
    await twmToggleBtn.waitFor({ state: 'visible' });
    await twmToggleBtn.click();
    const twmDrawer = page.locator('.session-view:visible [data-testid="two-way-merge-drawer"]');
    await twmDrawer.waitFor({ state: 'visible' });
    await twmDrawer.locator('[data-testid="btn-save-two-way-merge"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare 2-Way Merge drawer open');
    await twmToggleBtn.click();
    await twmDrawer.waitFor({ state: 'hidden' });

    // v1.7.0 Pro Tools — Semantic Outline Drawer
    const semanticBtn = page.locator('.session-view:visible [data-testid="btn-semantic-outline"]');
    await semanticBtn.waitFor({ state: 'visible' });
    await semanticBtn.click();
    const semanticDrawer = page.locator('.session-view:visible [data-testid="semantic-outline-drawer"]');
    await semanticDrawer.waitFor({ state: 'visible' });
    await page.waitForTimeout(150);
    await maybeCaptureDesktopScreenshot(page, viewport, 'v170-text-semantic-outline.png');
    const hideCosmeticToggle = semanticDrawer.locator('[data-testid="semantic-hide-cosmetic"]');
    await hideCosmeticToggle.waitFor({ state: 'visible' });
    const hideCosmeticInput =
      (await hideCosmeticToggle.evaluate((el) => el.tagName === 'INPUT'))
        ? hideCosmeticToggle
        : hideCosmeticToggle.locator('input[type="checkbox"]');
    await hideCosmeticInput.click();
    await page.waitForTimeout(60);
    await hideCosmeticInput.click();
    const semanticEntries = semanticDrawer.locator('[data-testid^="semantic-entry-"]');
    if ((await semanticEntries.count()) > 0) {
      await semanticEntries.first().click();
      await page.waitForTimeout(60);
    }
    await session.assertHealthy('Text Compare Semantic Outline drawer');
    await semanticDrawer.locator('[data-testid="semantic-drawer-close"]').click();
    await semanticDrawer.waitFor({ state: 'hidden' });

    // v1.7.0 Pro Tools — Bookmarks popover (toggle & clear)
    const bookmarksBtn = page.locator('.session-view:visible [data-testid="btn-bookmarks-menu"]');
    await bookmarksBtn.click();
    const bookmarksPopover = page.locator('.session-view:visible [data-testid="bookmarks-popover"]');
    await bookmarksPopover.waitFor({ state: 'visible' });
    await bookmarksPopover.locator('[data-testid="btn-bookmark-toggle"]').click();
    await page.waitForTimeout(60);
    const clearBmBtn = bookmarksPopover.locator('[data-testid="btn-bookmark-clear"]');
    await clearBmBtn.waitFor({ state: 'visible' });
    await clearBmBtn.click();
    await page.waitForTimeout(60);
    await session.assertHealthy('Text Compare Bookmarks popover');
    await bookmarksBtn.click();
    await bookmarksPopover.waitFor({ state: 'hidden' });

    // v1.7.0 Pro Tools — Sync Fold toggle & Fold All/Unfold All menu
    const syncFoldBtn = page.locator('.session-view:visible [data-testid="btn-sync-fold"]');
    await syncFoldBtn.click();
    await page.waitForTimeout(60);
    const foldMenuBtn = page.locator('.session-view:visible [data-testid="btn-fold-menu"]');
    await foldMenuBtn.click();
    const foldPopover = page.locator('.session-view:visible [data-testid="fold-popover"]');
    await foldPopover.waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Sync Fold popover');
    await foldPopover.locator('[data-testid="btn-fold-all"]').click();
    await page.waitForTimeout(60);
    await foldMenuBtn.click();
    await foldPopover.waitFor({ state: 'visible' });
    await foldPopover.locator('[data-testid="btn-unfold-all"]').click();
    await page.waitForTimeout(60);
    await syncFoldBtn.click();

    // v1.7.0 Pro Tools — Macros popover
    const macrosBtn = page.locator('.session-view:visible [data-testid="btn-macros-menu"]');
    await macrosBtn.click();
    const macrosPopover = page.locator('.session-view:visible [data-testid="macros-popover"]');
    await macrosPopover.waitFor({ state: 'visible' });
    await macrosPopover.locator('[data-testid="btn-macro-record"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Macros popover');
    await macrosBtn.click();
    await macrosPopover.waitFor({ state: 'hidden' });

    // v1.7.0 Pro Tools — Multi-Cursor popover
    const mcBtn = page.locator('.session-view:visible [data-testid="btn-multicursor-menu"]');
    await mcBtn.click();
    const mcPopover = page.locator('.session-view:visible [data-testid="multicursor-popover"]');
    await mcPopover.waitFor({ state: 'visible' });
    await mcPopover.locator('[data-testid="multicursor-find-input"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare Multi-Cursor popover');
    await mcBtn.click();
    await mcPopover.waitFor({ state: 'hidden' });

    // v1.12.0: Review Comments Drawer (add, filter, resolve, delete, close)
    const rcBtn = page.locator('.session-view:visible [data-testid="btn-review-comments"]');
    await rcBtn.waitFor({ state: 'visible' });
    await rcBtn.click();
    const rcDrawer = page.locator('.session-view:visible [data-testid="review-comments-drawer"]');
    await rcDrawer.waitFor({ state: 'visible' });
    await rcDrawer.locator('[data-testid="input-rc-line"]').fill('4');
    await rcDrawer.locator('[data-testid="input-rc-body"]').fill('E2E inline review note');
    await rcDrawer.locator('[data-testid="btn-rc-add"]').click();
    const rcCard = rcDrawer.locator('.rc-card').first();
    await rcCard.waitFor({ state: 'visible' });
    assert((await rcCard.innerText()).includes('E2E inline review note'), 'Review comment should appear in drawer');
    await session.assertHealthy('Text Compare v1.12.0 Review Comments Drawer');
    await rcDrawer.locator('[data-testid^="btn-rc-toggle-"]').first().click();
    await rcDrawer.locator('[data-testid="btn-rc-filter-resolved"]').click();
    assert((await rcDrawer.locator('.rc-card').count()) >= 1, 'Resolved filter should display resolved comment');
    await rcDrawer.locator('[data-testid="btn-rc-filter-all"]').click();
    await rcDrawer.locator('[data-testid^="btn-rc-delete-"]').first().click();
    await rcDrawer.locator('[data-testid="btn-rc-close"]').click();
    await rcDrawer.waitFor({ state: 'hidden' });

    // v1.12.0: Same-File Two-Range Compare Popover
    const srBtn = page.locator('.session-view:visible [data-testid="btn-self-range-compare"]');
    await srBtn.waitFor({ state: 'visible' });
    await srBtn.click();
    const srPopover = page.locator('.session-view:visible [data-testid="self-range-popover"]');
    await srPopover.waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare v1.12.0 Same-File Range Popover');
    await srPopover.locator('[data-testid="input-self-range-a-start"]').fill('1');
    await srPopover.locator('[data-testid="input-self-range-a-end"]').fill('5');
    await srPopover.locator('[data-testid="input-self-range-b-start"]').fill('6');
    await srPopover.locator('[data-testid="input-self-range-b-end"]').fill('10');
    await srPopover.locator('[data-testid="btn-run-self-range-compare"]').click();
    const scopedBanner = page.locator('.session-view:visible [data-testid="scoped-compare-banner"]');
    await scopedBanner.waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare v1.12.0 Same-File Range active');
    await scopedBanner.locator('[data-testid="btn-restore-full-file"]').click();
    await scopedBanner.waitFor({ state: 'hidden' });

    // v1.13.0: Cross-Format Structured Config Compare Modal
    const crossFmtBtn = page.locator('.session-view:visible [data-testid="btn-cross-format-compare"]');
    await crossFmtBtn.waitFor({ state: 'visible' });
    await crossFmtBtn.click();
    const crossFmtModal = page.locator('[data-testid="cross-format-compare-modal"]');
    await crossFmtModal.waitFor({ state: 'visible' });
    await page.waitForTimeout(100);
    await session.assertHealthy('Text Compare v1.13.0 Cross-Format Modal');
    await crossFmtModal.locator('[data-testid="tab-crossfmt-canonical"]').click();
    await page.waitForTimeout(60);
    await session.assertHealthy('Text Compare v1.13.0 Cross-Format Modal (Canonical tab)');
    await crossFmtModal.locator('[data-testid="btn-crossfmt-close"]').click();
    await crossFmtModal.waitFor({ state: 'hidden' });

    // v1.13.0: Document Structural Metadata Diff Modal
    const docStructBtn = page.locator('.session-view:visible [data-testid="btn-doc-structure-diff"]');
    await docStructBtn.waitFor({ state: 'visible' });
    await docStructBtn.click();
    const docStructModal = page.locator('[data-testid="doc-structure-modal"]');
    await docStructModal.waitFor({ state: 'visible' });
    await docStructModal.locator('[data-testid="doc-struct-metrics"]').waitFor({ state: 'visible' });
    await docStructModal.locator('[data-testid="doc-struct-headings"]').waitFor({ state: 'visible' });
    await docStructModal.locator('[data-testid="doc-struct-links"]').waitFor({ state: 'visible' });
    await docStructModal.locator('[data-testid="doc-struct-media"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare v1.13.0 Doc Structure Modal');
    await docStructModal.locator('[data-testid="btn-doc-struct-close"]').click();
    await docStructModal.waitFor({ state: 'hidden' });

    // v1.13.0: Find & Replace Capture-Group Preview ($1/$2) Strip
    await page.keyboard.press('Control+f');
    const findBar = page.locator('.session-view:visible [data-testid="text-find-replace-bar"]');
    await findBar.waitFor({ state: 'visible' });
    await findBar.locator('[data-testid="btn-find-regex"]').click();
    await findBar.locator('[data-testid="find-query-input"]').fill('([A-Za-z]+)');
    await findBar.locator('[data-testid="replace-query-input"]').fill('[$1]');
    await page.waitForTimeout(160);
    await findBar.locator('[data-testid="btn-find-capture-preview"]').click();
    await findBar.locator('[data-testid="find-capture-preview-strip"]').waitFor({ state: 'visible' });
    await findBar.locator('[data-testid="find-capture-total"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Text Compare v1.13.0 Capture-Group Preview Strip');
    await findBar.locator('[data-testid="btn-find-close"]').click();
    await findBar.waitFor({ state: 'hidden' });

    // Command Palette (Ctrl+K): open, verify v1.13 expanded power actions, filter, close
    await page.keyboard.press('Control+k');
    const palette = page.locator('[data-testid="command-palette-modal"]');
    await palette.waitFor({ state: 'visible' });
    const initialCmds = await palette.locator('.cmd-item').count();
    assert(initialCmds >= 14, `Expected >= 14 expanded command palette items, got ${initialCmds}`);
    const paletteInput = palette.locator('[data-testid="input-command-palette"]');
    await paletteInput.fill('Parquet');
    await page.waitForTimeout(80);
    const parquetCmdId = await palette.locator('.cmd-item').first().getAttribute('data-cmd-id');
    assert(parquetCmdId === 'new:tableCompare', `Expected Parquet search to rank new:tableCompare first, got ${parquetCmdId}`);
    await paletteInput.fill('表格');
    await page.waitForTimeout(80);
    const filteredCmds = await palette.locator('.cmd-item').count();
    assert(
      filteredCmds > 0 && filteredCmds < initialCmds,
      `Palette filter should narrow results (initial=${initialCmds}, filtered=${filteredCmds})`,
    );
    await session.assertHealthy('Text Compare v1.13.0 Expanded Command Palette');
    await page.keyboard.press('Escape');
    await palette.waitFor({ state: 'hidden' });
    await session.assertHealthy('Text Compare after closing palette');
  } finally {
    await session.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 4: 3-Way Text Merge
// ---------------------------------------------------------------------------
async function scenarioTextMerge({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    await launchHomeDemo(page, 'textMerge');
    const mergeLayout = page.locator('.merge-layout');
    await mergeLayout.waitFor({ state: 'visible' });

    // Verify Left, Base, Right panes and Merged output exist with real demo content
    assert((await mergeLayout.locator('.mh-pane.left').count()) > 0, 'Left merge pane should render');
    assert((await mergeLayout.locator('.mh-pane.base').count()) > 0, 'Base merge pane should render');
    assert((await mergeLayout.locator('.mh-pane.right').count()) > 0, 'Right merge pane should render');

    const fullMergeText = await mergeLayout.innerText();
    assert(fullMergeText.includes('order-engine-cn'), 'Left pane should contain order-engine-cn');
    assert(fullMergeText.includes('order-engine'), 'Base pane should contain order-engine');
    assert(fullMergeText.includes('maxConnections'), 'Merged output should include maxConnections');

    // Verify conflict hunk exists and Next/Prev Conflict jump highlights it
    const conflictHunks = mergeLayout.locator('.merge-hunk-block.mk-conflict');
    const conflictCount = await conflictHunks.count();
    assert(conflictCount >= 1, `Expected >= 1 conflict hunk in 3-way merge demo, got ${conflictCount}`);

    const toolbar = page.locator('.session-view:visible .session-toolbar');
    const nextConflictBtn = toolbar.locator('button.btn.sm', { hasText: /下一冲突|Next Conflict/i }).first();
    const prevConflictBtn = toolbar.locator('button.btn.sm', { hasText: /上一冲突|Prev Conflict/i }).first();
    await nextConflictBtn.click();
    await page.waitForTimeout(80);
    assert(
      (await mergeLayout.locator('.merge-hunk-block.merge-hunk-active').count()) === 1,
      'Next Conflict should activate a conflict hunk',
    );
    await prevConflictBtn.click();
    await page.waitForTimeout(80);
    assert(
      (await mergeLayout.locator('.merge-hunk-block.merge-hunk-active').count()) === 1,
      'Prev Conflict should keep an active conflict hunk',
    );

    // v1.13.0: Only Conflicts filter toggle & Regex Auto-Resolve Rules popover
    const onlyConflictsChk = page.locator('.session-view:visible [data-testid="chk-tm-only-conflicts"]');
    await onlyConflictsChk.waitFor({ state: 'visible' });
    await onlyConflictsChk.check();
    await page.waitForTimeout(60);
    const filteredHunks = await mergeLayout.locator('.merge-hunk-block').count();
    assert(filteredHunks >= 1 && filteredHunks <= conflictCount, `Only Conflicts should show <= ${conflictCount} conflict hunks (got ${filteredHunks})`);
    await session.assertHealthy('3-Way Text Merge v1.13.0 Only Conflicts filter');
    await onlyConflictsChk.uncheck();
    await page.waitForTimeout(60);

    const regexRulesBtn = page.locator('.session-view:visible [data-testid="btn-tm-regex-rules"]');
    await regexRulesBtn.waitFor({ state: 'visible' });
    await regexRulesBtn.click();
    const regexPopover = page.locator('.session-view:visible [data-testid="tm-regex-rules-popover"]');
    await regexPopover.waitFor({ state: 'visible' });
    await session.assertHealthy('3-Way Text Merge v1.13.0 Regex Auto-Resolve popover');
    await regexPopover.locator('[data-testid="input-tm-regex-pattern"]').fill('maxConnections');
    await regexPopover.locator('[data-testid="select-tm-regex-prefer"]').selectOption('right');
    await regexPopover.locator('[data-testid="btn-tm-regex-add"]').click();
    await regexPopover.locator('[data-testid="tm-regex-rule-item"]').first().waitFor({ state: 'visible' });
    await session.assertHealthy('3-Way Text Merge v1.13.0 Regex Auto-Resolve rule active');
    await regexPopover.locator('[data-testid="btn-tm-regex-clear"]').click();
    await page.waitForTimeout(60);
    await regexRulesBtn.click();
    await regexPopover.waitFor({ state: 'hidden' });

    // Resolve the first conflict with Take Left and verify resolved class updates
    const takeLeftBtn = conflictHunks.first().locator('.mh-actions button', { hasText: /采用左侧|Take Left/i }).first();
    await takeLeftBtn.click();
    await page.waitForTimeout(80);
    assert(
      (await conflictHunks.first().evaluate((el) => el.classList.contains('resolved'))) === true,
      'Conflict hunk should be marked resolved after Take Left',
    );

    // v1.8.0: Interactive conflict/diff minimap & code folding toggle
    const mergeMinimap = page.locator('.session-view:visible [data-testid="merge-minimap"]');
    await mergeMinimap.waitFor({ state: 'visible' });
    const minimapMarkers = mergeMinimap.locator('[data-testid^="merge-minimap-marker-"]');
    assert((await minimapMarkers.count()) >= 1, 'Merge minimap should render at least 1 change/conflict marker');
    await minimapMarkers.first().click();
    await page.waitForTimeout(60);
    const foldToggleBtn = page.locator('.session-view:visible [data-testid="btn-merge-fold-toggle"]');
    await foldToggleBtn.waitFor({ state: 'visible' });
    await foldToggleBtn.click();
    await page.waitForTimeout(60);
    await foldToggleBtn.click();

    // v1.10.0: Tree-Aware Structured 3-Way Semantic Merge popover & banner
    const structBtn = page.locator('.session-view:visible [data-testid="btn-structured-merge"]');
    await structBtn.waitFor({ state: 'visible' });
    await structBtn.click();
    const structPopover = page.locator('.session-view:visible [data-testid="structured-merge-popover"]');
    await structPopover.waitFor({ state: 'visible' });
    const structFmtSelect = structPopover.locator('[data-testid="select-structured-format"]');
    await structFmtSelect.waitFor({ state: 'visible' });
    const fmtOpts = await structFmtSelect.locator('option').evaluateAll((els) => els.map((o) => o.value));
    for (const expectedFmt of ['auto', 'json', 'yaml', 'xml', 'toml']) {
      assert(fmtOpts.includes(expectedFmt), `Structured merge format selector missing "${expectedFmt}"`);
    }
    await structFmtSelect.selectOption('json');
    await session.assertHealthy('3-Way Text Merge Structured Merge popover');
    await structPopover.locator('[data-testid="btn-run-structured-merge"]').click();
    const structBanner = page.locator('.session-view:visible [data-testid="structured-merge-banner"]');
    await structBanner.waitFor({ state: 'visible' });
    assert(
      (await structBanner.locator('[data-testid="structured-merge-format"]').innerText()).includes('JSON'),
      'Structured merge banner should show JSON format badge',
    );
    await structBanner.locator('[data-testid="structured-conflicts-list"]').waitFor({ state: 'visible' });
    await structBanner.locator('[data-testid="btn-apply-structured-merge"]').waitFor({ state: 'visible' });
    await session.assertHealthy('3-Way Text Merge Structured Merge banner & conflicts');

    // v1.12.0: Word-Level Auto-Merge toggle & SVG Bezier Ribbons toggle
    const wordAutoChk = page.locator('.session-view:visible [data-testid="chk-tm-word-auto-merge"]');
    await wordAutoChk.waitFor({ state: 'visible' });
    const wasWordChecked = await wordAutoChk.isChecked();
    if (wasWordChecked) {
      await wordAutoChk.uncheck();
      await page.waitForTimeout(80);
      await wordAutoChk.check();
    } else {
      await wordAutoChk.check();
      await page.waitForTimeout(80);
    }
    const ribbonsSvg = page.locator('.session-view:visible [data-testid="tm-bezier-ribbons"]');
    await ribbonsSvg.waitFor({ state: 'visible' });
    const ribbonsBtn = page.locator('.session-view:visible [data-testid="btn-tm-toggle-ribbons"]');
    await ribbonsBtn.click();
    await ribbonsSvg.waitFor({ state: 'hidden' });
    await ribbonsBtn.click();
    await ribbonsSvg.waitFor({ state: 'visible' });
    await session.assertHealthy('3-Way Text Merge v1.12.0 Word Auto-Merge & Ribbons');

    await session.assertHealthy('3-Way Text Merge');
  } finally {
    await session.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 5: Table, Picture, Hex & Patch Views
// ---------------------------------------------------------------------------
async function scenarioMultiModes({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    // 5A. Table Compare: open via More Modes menu + load built-in demo
    await openModeFromMoreMenu(page, /表格比较|Table Compare/i);
    await session.assertHealthy('Table Compare empty tab via More Modes');
    await runPaletteCommand(page, 'demo:tableCompare');
    const tblStats = page.locator('.session-view:visible .tbl-stats');
    await tblStats.waitFor({ state: 'visible' });
    const tblRows = page.locator('.session-view:visible .t-row');
    await tblRows.first().waitFor({ state: 'visible' });
    assert((await tblRows.count()) >= 4, `Expected >= 4 table diff rows, got ${await tblRows.count()}`);
    assert((await tblStats.innerText()).includes('CD-101') === false, 'Stats bar should render numeric summaries');
    const tblCanvasText = await page.locator('.session-view:visible .tbl-canvas').innerText();
    assert(tblCanvasText.includes('CD-101') && tblCanvasText.includes('CD-102'), 'Table demo should render SKU rows');

    // v1.8.0: Formula Comparison Mode toggle
    const formulaToggle = page.locator('.session-view:visible [data-testid="btn-table-compare-formulas"]');
    await formulaToggle.waitFor({ state: 'visible' });
    await formulaToggle.click();
    await page.waitForTimeout(100);
    assert((await formulaToggle.getAttribute('aria-pressed')) === 'true', 'Formula comparison toggle should activate');
    await session.assertHealthy('Table Compare formula mode active');
    await formulaToggle.click();
    await page.waitForTimeout(100);
    assert((await formulaToggle.getAttribute('aria-pressed')) === 'false', 'Formula comparison toggle should deactivate');

    // v1.11.0: Fixed-Widths input, Column Summaries bar & 3-Way Table Merge toggle
    const fixedWidthsIn = page.locator('.session-view:visible [data-testid="input-table-fixed-widths"]');
    await fixedWidthsIn.waitFor({ state: 'visible' });
    const colSummaryBar = page.locator('.session-view:visible [data-testid="table-column-summary-bar"]');
    if (await colSummaryBar.isVisible()) {
      await session.assertHealthy('Table Compare Column Summaries bar');
      const collapseBtn = colSummaryBar.locator('[data-testid="btn-table-col-summary-collapse"]');
      await collapseBtn.click();
      await page.waitForTimeout(60);
      await collapseBtn.click();
    }

    const merge3Btn = page.locator('.session-view:visible [data-testid="btn-table-mode-merge3"]');
    await merge3Btn.waitFor({ state: 'visible' });
    await merge3Btn.click();
    const tableBaseInput = page.locator('.session-view:visible [data-testid="input-table-base-path"]');
    await tableBaseInput.waitFor({ state: 'visible' });
    const mergeLeftVal = await page.locator('.session-view:visible [data-testid="input-table-merge-left-path"]').inputValue();
    await tableBaseInput.fill(mergeLeftVal);
    await page.locator('.session-view:visible [data-testid="btn-table-run-merge3"]').click();
    await page.locator('.session-view:visible [data-testid="table-merge-grid"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="table-merge-summary"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="btn-table-export-merged"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Table Compare v1.11.0 3-Way Merge active');
    await page.locator('.session-view:visible [data-testid="btn-table-mode-compare"]').click();
    await tblStats.waitFor({ state: 'visible' });

    // v1.12.0: Table Filter Expression (live filtering + syntax error + clear), Norm Dates/Currency & Group-By Pivot
    const filterExprIn = page.locator('.session-view:visible [data-testid="input-table-filter-expr"]');
    await filterExprIn.waitFor({ state: 'visible' });
    await filterExprIn.fill("$1 != ''");
    await page.locator('.session-view:visible [data-testid="table-filter-expr-count"]').waitFor({ state: 'visible' });
    await filterExprIn.fill('$1 >>>');
    await page.locator('.session-view:visible [data-testid="table-filter-expr-error"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Table Compare v1.12.0 Filter Expression error state');
    await page.locator('.session-view:visible [data-testid="btn-table-filter-expr-clear"]').click();
    assert((await filterExprIn.inputValue()) === '', 'Table filter expression should clear cleanly');

    const normDatesChk = page.locator('.session-view:visible [data-testid="chk-table-norm-dates"]');
    const normCurrChk = page.locator('.session-view:visible [data-testid="chk-table-norm-currency"]');
    await normDatesChk.check();
    await normCurrChk.check();
    await page.waitForTimeout(80);
    await normDatesChk.uncheck();
    await normCurrChk.uncheck();

    const groupByBtn = page.locator('.session-view:visible [data-testid="btn-table-group-by"]');
    await groupByBtn.waitFor({ state: 'visible' });
    await groupByBtn.click();
    const groupByPanel = page.locator('.session-view:visible [data-testid="table-group-by-panel"]');
    await groupByPanel.waitFor({ state: 'visible' });
    await groupByPanel.locator('.tbl-pivot-table tbody tr').first().waitFor({ state: 'visible' });
    await session.assertHealthy('Table Compare v1.12.0 Group-By Pivot drawer');
    await groupByBtn.click();
    await groupByPanel.waitFor({ state: 'hidden' });

    // v1.13.0: Live PostgreSQL / MySQL Database Diff Modal
    const liveDbBtn = page.locator('.session-view:visible [data-testid="btn-table-live-db"]');
    await liveDbBtn.waitFor({ state: 'visible' });
    await liveDbBtn.click();
    const liveDbModal = page.locator('[data-testid="live-db-connect-modal"]');
    await liveDbModal.waitFor({ state: 'visible' });
    const leftDbPort = liveDbModal.locator('[data-testid="input-livedb-left-port"]');
    assert((await leftDbPort.inputValue()) === '5432', 'Live DB default PostgreSQL port should be 5432');
    await liveDbModal.locator('[data-testid="select-livedb-left-kind"]').selectOption('mysql');
    assert((await leftDbPort.inputValue()) === '3306', 'Live DB MySQL auto-port should switch to 3306');
    await liveDbModal.locator('[data-testid="select-livedb-left-kind"]').selectOption('postgres');
    assert((await leftDbPort.inputValue()) === '5432', 'Live DB PostgreSQL auto-port should switch back to 5432');
    await session.assertHealthy('Table Compare v1.13.0 Live DB Modal (Schema tab)');
    await liveDbModal.locator('[data-testid="tab-livedb-data"]').click();
    await liveDbModal.locator('[data-testid="livedb-data-pane"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Table Compare v1.13.0 Live DB Modal (Table Data tab)');
    await liveDbModal.locator('[data-testid="btn-live-db-close"]').click();
    await liveDbModal.waitFor({ state: 'hidden' });

    await session.assertHealthy('Table Compare demo');

    // 5B. Picture Compare: open via More Modes menu + load built-in demo
    await openModeFromMoreMenu(page, /图片比较|Picture Compare/i);
    await session.assertHealthy('Picture Compare empty tab via More Modes');
    await runPaletteCommand(page, 'demo:pictureCompare');
    const picStats = page.locator('.session-view:visible .pic-stats');
    await picStats.waitFor({ state: 'visible' });
    const stageImgs = page.locator('.session-view:visible img.stage-img');
    await stageImgs.first().waitFor({ state: 'visible' });
    const imgDimensions = await stageImgs.evaluateAll((imgs) =>
      imgs.map((img) => ({ complete: img.complete, w: img.naturalWidth, h: img.naturalHeight })),
    );
    assert(imgDimensions.length >= 2, `Expected >= 2 rendered stage images, got ${imgDimensions.length}`);
    for (const dim of imgDimensions) {
      assert(dim.w > 0 && dim.h > 0, `Stage image failed to load (got ${dim.w}x${dim.h})`);
    }
    // v1.11.0: SSIM & PSNR badges, Export HTML Report button & 3-Way Image Compare toggle
    await page.locator('.session-view:visible [data-testid="pic-ssim-badge"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="pic-psnr-badge"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="btn-pic-export-html"]').waitFor({ state: 'visible' });
    const pic3WayBtn = page.locator('.session-view:visible [data-testid="btn-pic-three-way"]');
    await pic3WayBtn.waitFor({ state: 'visible' });
    await pic3WayBtn.click();
    await page.locator('.session-view:visible [data-testid="pic-three-way-pair-bar"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="input-pic-base-path"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="pic-three-way-grid"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Picture Compare v1.11.0 3-Way Compare active');
    await pic3WayBtn.click();
    await page.locator('.session-view:visible [data-testid="pic-three-way-pair-bar"]').waitFor({ state: 'hidden' });

    // v1.12.0: Picture ROI Crop & Pixel Ruler toggles
    const roiBtn = page.locator('.session-view:visible [data-testid="btn-pic-roi-mode"]');
    await roiBtn.waitFor({ state: 'visible' });
    await roiBtn.click();
    const roiBar = page.locator('.session-view:visible [data-testid="pic-roi-bar"]');
    await roiBar.waitFor({ state: 'visible' });
    await roiBar.locator('[data-testid="btn-pic-roi-apply"]').click();
    await roiBar.locator('[data-testid="pic-roi-active-pill"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Picture Compare v1.12.0 ROI Crop active');
    await roiBar.locator('[data-testid="btn-pic-roi-reset"]').click();
    await roiBtn.click();
    await roiBar.waitFor({ state: 'hidden' });

    const rulerBtn = page.locator('.session-view:visible [data-testid="btn-pic-ruler"]');
    await rulerBtn.waitFor({ state: 'visible' });
    await rulerBtn.click();
    await page.locator('.session-view:visible [data-testid="pic-ruler-readout"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Picture Compare v1.12.0 Pixel Ruler active');
    await rulerBtn.click();

    // v1.13.0: Color-Blindness Accessibility Simulation selector & Video Compare Workbench toggle
    const colorBlindSel = page.locator('.session-view:visible [data-testid="select-pic-colorblind"]');
    await colorBlindSel.waitFor({ state: 'visible' });
    const cbOpts = await colorBlindSel.locator('option').evaluateAll((els) => els.map((o) => o.value));
    for (const mode of ['none', 'protanopia', 'deuteranopia', 'tritanopia', 'achromatopsia']) {
      assert(cbOpts.includes(mode), `Color-blindness selector missing "${mode}"`);
    }
    await colorBlindSel.selectOption('protanopia');
    await page.locator('.session-view:visible [data-testid="pic-colorblind-badge"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Picture Compare v1.13.0 Color-Blindness Protanopia active');
    await colorBlindSel.selectOption('none');
    await page.locator('.session-view:visible [data-testid="pic-colorblind-badge"]').waitFor({ state: 'hidden' });

    const videoToggleBtn = page.locator('.session-view:visible [data-testid="btn-pic-video-compare"]');
    await videoToggleBtn.waitFor({ state: 'visible' });
    await videoToggleBtn.click();
    const videoPane = page.locator('.session-view:visible [data-testid="video-compare-pane"]');
    await videoPane.waitFor({ state: 'visible' });
    await videoPane.locator('[data-testid="btn-video-play-toggle"]').waitFor({ state: 'visible' });
    await videoPane.locator('[data-testid="btn-video-step-prev"]').waitFor({ state: 'visible' });
    await videoPane.locator('[data-testid="btn-video-step-next"]').waitFor({ state: 'visible' });
    await videoPane.locator('[data-testid="btn-video-diff-frame"]').waitFor({ state: 'visible' });
    await videoPane.locator('[data-testid="video-meta-table"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Picture Compare v1.13.0 Video Compare workbench active');
    await videoToggleBtn.click();
    await videoPane.waitFor({ state: 'hidden' });

    await session.assertHealthy('Picture Compare demo');

    // 5C. Hex Compare: open via More Modes menu + load built-in demo
    await openModeFromMoreMenu(page, /十六进制|Hex Compare/i);
    await session.assertHealthy('Hex Compare empty tab via More Modes');
    await runPaletteCommand(page, 'demo:hexCompare');
    const hexScroll = page.locator('.session-view:visible .hex-scroll');
    await hexScroll.waitFor({ state: 'visible' });
    const hexRows = page.locator('.session-view:visible .hex-row:not(.header)');
    assert((await hexRows.count()) >= 10, `Expected >= 10 hex rows, got ${await hexRows.count()}`);
    const diffBytes = await page.locator('.session-view:visible .hx-b.diff').count();
    assert(diffBytes > 0, `Expected differing hex bytes highlighted, got ${diffBytes}`);
    await page.locator('.session-view:visible .hex-subbar').waitFor({ state: 'visible' });

    // v1.11.0: Hex Multi-Encoding selector (ASCII / UTF-8 / UTF-16LE / GBK / EBCDIC)
    const hexEncSelect = page.locator('.session-view:visible [data-testid="select-hex-text-encoding"]');
    await hexEncSelect.waitFor({ state: 'visible' });
    const encOpts = await hexEncSelect.locator('option').evaluateAll((els) => els.map((o) => o.value));
    for (const expectedEnc of ['ascii', 'utf8', 'utf16le', 'gbk', 'ebcdic']) {
      assert(encOpts.includes(expectedEnc), `Hex encoding selector missing "${expectedEnc}"`);
    }
    for (const enc of ['utf8', 'utf16le', 'gbk', 'ebcdic', 'ascii']) {
      await hexEncSelect.selectOption(enc);
      await page.waitForTimeout(40);
    }
    await session.assertHealthy('Hex Compare v1.11.0 multi-encoding selector');

    // v1.11.0: Hex Analysis Drawer (Checksums / Entropy / Strings tabs)
    const hexAnalysisBtn = page.locator('.session-view:visible [data-testid="btn-hex-analysis-drawer"]');
    await hexAnalysisBtn.waitFor({ state: 'visible' });
    await hexAnalysisBtn.click();
    const hexAnalysisDrawer = page.locator('.session-view:visible [data-testid="hex-analysis-drawer"]');
    await hexAnalysisDrawer.waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="had-panel-checksums"]').waitFor({ state: 'visible' });
    await page.waitForTimeout(100);
    await session.assertHealthy('Hex Analysis Drawer (Checksums tab)');
    await hexAnalysisDrawer.locator('[data-testid="had-tab-entropy"]').click();
    await hexAnalysisDrawer.locator('[data-testid="had-panel-entropy"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('.had-entropy-svg').waitFor({ state: 'visible' });
    await session.assertHealthy('Hex Analysis Drawer (Entropy tab)');
    await hexAnalysisDrawer.locator('[data-testid="had-tab-strings"]').click();
    await hexAnalysisDrawer.locator('[data-testid="had-panel-strings"]').waitFor({ state: 'visible' });
    await page.waitForTimeout(80);
    await session.assertHealthy('Hex Analysis Drawer (Strings tab)');

    // v1.12.0: Hex Analysis Drawer Custom Template & Disassembly tabs (x86_64 / wasm / arm64)
    await hexAnalysisDrawer.locator('[data-testid="tab-hex-custom-template"]').click();
    await hexAnalysisDrawer.locator('[data-testid="had-panel-custom-template"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="hex-custom-template-tree"]').waitFor({ state: 'visible' });
    await page.waitForTimeout(100);
    await session.assertHealthy('Hex Analysis Drawer v1.12.0 (Custom Template tab)');

    await hexAnalysisDrawer.locator('[data-testid="tab-hex-disasm"]').click();
    await hexAnalysisDrawer.locator('[data-testid="had-panel-disasm"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="hex-disasm-table"]').waitFor({ state: 'visible' });
    const disasmArchSel = hexAnalysisDrawer.locator('[data-testid="select-hex-disasm-arch"]');
    for (const arch of ['wasm', 'arm64', 'x86_64']) {
      await disasmArchSel.selectOption(arch);
      await page.waitForTimeout(80);
    }
    await session.assertHealthy('Hex Analysis Drawer v1.12.0 (Disassembly tab)');

    // v1.13.0: Hex Analysis Drawer Tab 6 Extended Inspector (Bit-flip + Types + Code Snippet Export)
    await hexAnalysisDrawer.locator('[data-testid="tab-hex-ext-inspector"]').click();
    await hexAnalysisDrawer.locator('[data-testid="had-panel-ext-inspector"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="hex-ext-bitfield"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="hex-ext-types-grid"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="hex-code-snippet-preview"]').waitFor({ state: 'visible' });
    await hexAnalysisDrawer.locator('[data-testid="btn-hex-bit-7"]').click();
    const snippetFmtSel = hexAnalysisDrawer.locator('[data-testid="select-hex-code-format"]');
    for (const fmt of ['rust_slice', 'python_bytes', 'base64', 'hexdump', 'c_array']) {
      await snippetFmtSel.selectOption(fmt);
      await page.waitForTimeout(30);
    }
    await session.assertHealthy('Hex Analysis Drawer v1.13.0 (Tab 6 Extended Inspector)');

    await hexAnalysisBtn.click();
    await hexAnalysisDrawer.waitFor({ state: 'hidden' });

    // v1.13.0: Hex Manual Byte Offset Shift + Wildcard Hex & Regex ASCII Search
    const leftShiftIn = page.locator('.session-view:visible [data-testid="input-hex-left-shift"]');
    const rightShiftIn = page.locator('.session-view:visible [data-testid="input-hex-right-shift"]');
    const resetShiftBtn = page.locator('.session-view:visible [data-testid="btn-hex-reset-shift"]');
    await leftShiftIn.waitFor({ state: 'visible' });
    await rightShiftIn.waitFor({ state: 'visible' });
    await leftShiftIn.fill('4');
    await leftShiftIn.press('Enter');
    await page.waitForTimeout(80);
    assert((await resetShiftBtn.isDisabled()) === false, 'Hex Reset Shift button should enable after entering offset');
    await session.assertHealthy('Hex Compare v1.13.0 Manual Byte Offset Shift');
    await resetShiftBtn.click();
    await page.waitForTimeout(60);

    const hexFindModeSel = page.locator('.session-view:visible [data-testid="select-hex-find-mode"]');
    await hexFindModeSel.selectOption('wildcard');
    await page.locator('.session-view:visible input[placeholder="48 8B ?? 4?"]').fill('?? ??');
    await page.locator('.session-view:visible [data-testid="btn-hex-find"]').click();
    await page.locator('.session-view:visible [data-testid="hex-pattern-matches-bar"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="hex-pattern-match-chip"]').first().waitFor({ state: 'visible' });
    await session.assertHealthy('Hex Compare v1.13.0 Wildcard Hex Search');

    await hexFindModeSel.selectOption('regexAscii');
    await page.locator('.session-view:visible [data-testid="btn-hex-regex-case"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible input[placeholder*="HTTP/"]').fill('[A-Za-z]{2}');
    await page.locator('.session-view:visible [data-testid="btn-hex-find"]').click();
    await page.waitForTimeout(80);
    await session.assertHealthy('Hex Compare v1.13.0 Regex ASCII Search');
    await hexFindModeSel.selectOption('hex');

    // v1.12.0: Hex Offset Bookmarks Popover
    const hexBmBtn = page.locator('.session-view:visible [data-testid="btn-hex-bookmark"]');
    await hexBmBtn.waitFor({ state: 'visible' });
    await hexBmBtn.click();
    const hexBmPop = page.locator('.session-view:visible [data-testid="hex-bookmark-popover"]');
    await hexBmPop.waitFor({ state: 'visible' });
    await session.assertHealthy('Hex Compare v1.12.0 Offset Bookmarks popover');
    await hexBmPop.locator('[data-testid="input-hex-bookmark-label"]').fill('E2EHeader');
    await hexBmPop.locator('[data-testid="btn-hex-bookmark-add"]').click();
    await page.waitForTimeout(60);
    await hexBmBtn.click();
    await hexBmPop.waitFor({ state: 'hidden' });

    // v1.12.0: Hex 3-Way Merge mode toggle + load 3-way page
    const hexLeftVal = await page.locator('.session-view:visible .path-bar-grid input').first().inputValue();
    const hex3WayBtn = page.locator('.session-view:visible [data-testid="btn-hex-three-way"]');
    await hex3WayBtn.waitFor({ state: 'visible' });
    await hex3WayBtn.click();
    const hex3WayBar = page.locator('.session-view:visible [data-testid="hex-three-way-bar"]');
    await hex3WayBar.waitFor({ state: 'visible' });
    await hex3WayBar.locator('[data-testid="input-hex-base-path"]').fill(hexLeftVal);
    await hex3WayBar.locator('[data-testid="btn-hex-load-three-way"]').click();
    await page.locator('.session-view:visible [data-testid="hex-three-way-grid"] .hx-tw-grid-row').nth(1).waitFor({ state: 'visible' });
    await session.assertHealthy('Hex Compare v1.12.0 3-Way Merge grid');
    await hex3WayBtn.click();
    await hex3WayBar.waitFor({ state: 'hidden' });

    // v1.12.0: Hex IPS/BPS Binary Patch Modal
    const hexPatchBtn = page.locator('.session-view:visible [data-testid="btn-hex-binary-patch"]');
    await hexPatchBtn.waitFor({ state: 'visible' });
    await hexPatchBtn.click();
    const hexPatchModal = page.locator('.session-view:visible [data-testid="hex-binary-patch-modal"]');
    await hexPatchModal.waitFor({ state: 'visible' });
    await hexPatchModal.locator('[data-testid="select-hex-patch-format"]').selectOption('ips');
    await hexPatchModal.locator('[data-testid="select-hex-patch-format"]').selectOption('bps');
    await session.assertHealthy('Hex Compare v1.12.0 Binary Patch modal');
    await hexPatchModal.locator('.hx-info-head button').click();
    await hexPatchModal.waitFor({ state: 'hidden' });

    // v1.8.0: Binary Structure Template drawer toggle
    const structBtn = page.locator('.session-view:visible [data-testid="btn-hex-struct-template"]');
    await structBtn.waitFor({ state: 'visible' });
    await structBtn.click();
    const structDrawer = page.locator('.session-view:visible [data-testid="hex-struct-drawer"]');
    await structDrawer.waitFor({ state: 'visible' });
    await page.waitForTimeout(100);
    await session.assertHealthy('Hex Compare binary structure drawer open');
    await structBtn.click();
    await structDrawer.waitFor({ state: 'hidden' });
    await session.assertHealthy('Hex Compare demo');

    // 5D. Patch Apply: open via More Modes menu + click built-in Sample button
    await openModeFromMoreMenu(page, /补丁应用|Apply Patch/i);
    const patchToolbar = page.locator('.session-view:visible .session-toolbar');
    await patchToolbar.waitFor({ state: 'visible' });
    const sampleBtn = patchToolbar.locator('button.btn.sm', { hasText: /示例|Sample/i }).first();
    await sampleBtn.click();
    const paMetrics = page.locator('.session-view:visible .pa-metrics');
    await paMetrics.waitFor({ state: 'visible' });
    const paPills = await page.locator('.session-view:visible .pa-side-pills').innerText();
    assert(paPills.includes('✓'), `Patch Apply should report applied hunks (got "${paPills}")`);

    // v1.8.0: Directory Batch Patch mode switch & rollback notice
    const dirModeBtn = page.locator('.session-view:visible [data-testid="btn-patch-mode-dir"]');
    await dirModeBtn.waitFor({ state: 'visible' });
    await dirModeBtn.click();
    const targetDirInput = page.locator('.session-view:visible [data-testid="patch-target-dir-input"]');
    await targetDirInput.waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="patch-rollback-notice"]').waitFor({ state: 'visible' });
    await page.locator('.session-view:visible [data-testid="patch-batch-results"]').waitFor({ state: 'visible' });
    await targetDirInput.fill('/tmp/cleardiff-patch-root');
    const dryRunBtn = page.locator('.session-view:visible [data-testid="btn-patch-batch-dry-run"]');
    assert((await dryRunBtn.isDisabled()) === false, 'Batch dry-run button should enable once target dir & patch text are set');
    await session.assertHealthy('Patch Apply v1.8.0 directory batch mode');
    await page.locator('.session-view:visible [data-testid="btn-patch-mode-single"]').click();
    await session.assertHealthy('Patch Apply demo');
  } finally {
    await session.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 6: Git Workbench & Remote Compare
// ---------------------------------------------------------------------------
async function scenarioGitAndRemote({ browser, baseUrl, viewport }) {
  // 6A. Git Workbench in clean browser mode
  const gitSession = await createCleanPage(browser, baseUrl, viewport);
  try {
    const { page } = gitSession;
    await openModeFromMoreMenu(page, /Git/i);
    await page.locator('.session-view:visible .git-vcs-topbar').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Workbench empty view via More Modes');

    await launchHomeDemo(page, 'gitCompare');
    const gitRoot = page.locator('.session-view:visible.git-workbench');
    await gitRoot.waitFor({ state: 'visible' });
    const fileRows = gitRoot.locator('.git-file-row');
    await fileRows.first().waitFor({ state: 'visible' });
    const fileCount = await fileRows.count();
    assert(fileCount >= 2, `Expected >= 2 changed files in Git demo, got ${fileCount}`);
    await gitRoot.locator('.git-summary-pills').waitFor({ state: 'visible' });

    // v1.10.0: GitBranchSyncBar render, toolbar wrap safety & popover checks
    const branchSyncBar = gitRoot.locator('[data-testid="git-branch-sync-bar"]');
    await branchSyncBar.waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="select-git-branch"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-create-branch-toggle"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-delete-branch-toggle"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-fetch"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-pull"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-push"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-merge-toggle"]').waitFor({ state: 'visible' });
    await branchSyncBar.locator('[data-testid="btn-git-abort-merge"]').waitFor({ state: 'visible' });

    // Verify zero horizontal clipping / overflow on GitBranchSyncBar controls at both 1280x800 & 900x700
    const gitBarMetrics = await branchSyncBar.evaluate((bar) => {
      const vw = window.innerWidth;
      const br = bar.getBoundingClientRect();
      const clippedControls = [];
      for (const ctrl of bar.querySelectorAll('button, select')) {
        if (ctrl.closest('.git-bs-popover')) continue;
        const st = window.getComputedStyle(ctrl);
        if (st.display === 'none' || st.visibility === 'hidden') continue;
        const r = ctrl.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) continue;
        if (r.left < -1 || r.right > vw + 1 || r.right > br.right + 2) {
          clippedControls.push({
            testid: ctrl.getAttribute('data-testid') || ctrl.textContent?.trim().slice(0, 24),
            left: Math.round(r.left),
            right: Math.round(r.right),
            vw,
          });
        }
      }
      return {
        scrollWidth: bar.scrollWidth,
        clientWidth: bar.clientWidth,
        barRight: Math.round(br.right),
        vw,
        clippedControls,
      };
    });
    assert(
      gitBarMetrics.scrollWidth <= gitBarMetrics.clientWidth + 2 &&
        gitBarMetrics.barRight <= gitBarMetrics.vw + 1 &&
        gitBarMetrics.clippedControls.length === 0,
      `GitBranchSyncBar wrap/clip issue: ${JSON.stringify(gitBarMetrics)}`,
    );

    // Open & close Create Branch, Sync Options, and Merge popovers cleanly
    await branchSyncBar.locator('[data-testid="btn-git-create-branch-toggle"]').click();
    const createPop = branchSyncBar.locator('[data-testid="git-create-branch-popover"]');
    await createPop.waitFor({ state: 'visible' });
    await gitSession.assertHealthy('GitBranchSyncBar Create Branch popover');
    await page.keyboard.press('Escape');
    await createPop.waitFor({ state: 'hidden' });

    await branchSyncBar.locator('[data-testid="btn-git-sync-opts-toggle"]').click();
    const syncOptsPop = branchSyncBar.locator('[data-testid="git-sync-opts-popover"]');
    await syncOptsPop.waitFor({ state: 'visible' });
    await gitSession.assertHealthy('GitBranchSyncBar Sync Options popover');
    await page.keyboard.press('Escape');
    await syncOptsPop.waitFor({ state: 'hidden' });

    await branchSyncBar.locator('[data-testid="btn-git-merge-toggle"]').click();
    const mergePop = branchSyncBar.locator('[data-testid="git-merge-popover"]');
    await mergePop.waitFor({ state: 'visible' });
    await gitSession.assertHealthy('GitBranchSyncBar Merge Branch popover');
    await page.keyboard.press('Escape');
    await mergePop.waitFor({ state: 'hidden' });

    // v1.11.0: Git Commit Graph toggle (multi-lane DAG SVG & pair compare controls)
    const graphToggleBtn = gitRoot.locator('[data-testid="btn-git-commit-graph"]');
    await graphToggleBtn.waitFor({ state: 'visible' });
    await graphToggleBtn.click();
    const commitGraph = gitRoot.locator('[data-testid="git-commit-graph"]');
    await commitGraph.waitFor({ state: 'visible' });
    const graphRows = commitGraph.locator('[data-testid="gcg-commit-row"]');
    await graphRows.first().waitFor({ state: 'visible' });
    assert((await graphRows.count()) >= 2, `Expected >= 2 commit graph rows, got ${await graphRows.count()}`);
    assert((await commitGraph.locator('svg.gcg-svg').count()) >= 2, 'Commit graph should render SVG rails');
    await gitSession.assertHealthy('Git Workbench v1.11.0 Commit Graph open');
    await graphToggleBtn.click();
    await commitGraph.waitFor({ state: 'hidden' });

    // Switch sidebar tab to Commits and verify Cherry-Pick button + back to Files
    const commitsTab = gitRoot.locator('.git-stab').nth(1);
    await commitsTab.click();
    await page.waitForTimeout(100);
    assert(await gitRoot.locator('.git-search-input').isVisible(), 'Git Commits search box should be visible');
    await gitRoot.locator('[data-testid="btn-git-cherry-pick"]').first().waitFor({ state: 'visible' });
    await gitRoot.locator('.git-stab').nth(0).click();
    await fileRows.first().waitFor({ state: 'visible' });

    // v1.8.0: Git Commit Panel visibility & form interaction
    const commitPanel = gitRoot.locator('[data-testid="git-commit-panel"]');
    await commitPanel.waitFor({ state: 'visible' });
    const commitMsgInput = commitPanel.locator('[data-testid="git-commit-message"]');
    const commitSubmitBtn = commitPanel.locator('[data-testid="btn-git-commit"]');
    assert((await commitSubmitBtn.isDisabled()) === true, 'Git commit button should be disabled when message is empty');
    await commitMsgInput.fill('chore: verify v1.8.0 commit panel');
    assert((await commitSubmitBtn.isDisabled()) === false, 'Git commit button should enable when message is entered');
    const amendChk = commitPanel.locator('[data-testid="git-commit-amend"]');
    await amendChk.check();
    assert(await amendChk.isChecked(), 'Git commit amend checkbox should toggle on');
    await amendChk.uncheck();
    await commitMsgInput.fill('');

    // v1.12.0: Git Advanced Modal (5 tabs: Amend, Rebase, Reflog, Worktrees, PR & SVN)
    const gitAdvBtn = gitRoot.locator('[data-testid="btn-git-advanced-modal"]');
    await gitAdvBtn.waitFor({ state: 'visible' });
    await gitAdvBtn.click();
    const gitAdvModal = page.locator('[data-testid="git-advanced-modal"]');
    await gitAdvModal.waitFor({ state: 'visible' });
    await gitAdvModal.locator('[data-testid="panel-git-adv-amend"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Advanced Modal v1.12.0 (Amend tab)');

    await gitAdvModal.locator('[data-testid="tab-git-adv-rebase"]').click();
    await gitAdvModal.locator('[data-testid="panel-git-adv-rebase"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Advanced Modal v1.12.0 (Rebase tab)');

    await gitAdvModal.locator('[data-testid="tab-git-adv-reflog"]').click();
    await gitAdvModal.locator('[data-testid="panel-git-adv-reflog"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Advanced Modal v1.12.0 (Reflog tab)');

    await gitAdvModal.locator('[data-testid="tab-git-adv-worktrees"]').click();
    await gitAdvModal.locator('[data-testid="panel-git-adv-worktrees"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Advanced Modal v1.12.0 (Worktrees tab)');

    await gitAdvModal.locator('[data-testid="tab-git-adv-pr-svn"]').click();
    await gitAdvModal.locator('[data-testid="panel-git-adv-pr-svn"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Advanced Modal v1.12.0 (PR & SVN tab)');

    await page.keyboard.press('Escape');
    await gitAdvModal.waitFor({ state: 'hidden' });

    // v1.13.0: Git Bisect, Tags & Format-Patch/AM Modal (3 tabs)
    const gitBisectBtn = gitRoot.locator('[data-testid="btn-git-bisect-tag-modal"]');
    await gitBisectBtn.waitFor({ state: 'visible' });
    await gitBisectBtn.click();
    const gitBisectModal = page.locator('[data-testid="git-bisect-tag-modal"]');
    await gitBisectModal.waitFor({ state: 'visible' });
    await gitBisectModal.locator('[data-testid="panel-git-bisect"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Bisect & Tags Modal v1.13.0 (Bisect tab)');

    await gitBisectModal.locator('[data-testid="tab-git-tags"]').click();
    await gitBisectModal.locator('[data-testid="panel-git-tags"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Bisect & Tags Modal v1.13.0 (Tags tab)');

    await gitBisectModal.locator('[data-testid="tab-git-patches"]').click();
    await gitBisectModal.locator('[data-testid="panel-git-patches"]').waitFor({ state: 'visible' });
    await gitSession.assertHealthy('Git Bisect & Tags Modal v1.13.0 (Format-Patch & AM tab)');

    await page.keyboard.press('Escape');
    await gitBisectModal.waitFor({ state: 'hidden' });

    await gitSession.assertHealthy('Git Workbench demo');
  } finally {
    await gitSession.dispose();
  }

  // 6B. Remote Compare modal (desktop IPC runtime check for protocol selector)
  const remoteSession = await createCleanPage(browser, baseUrl, viewport, {
    desktopTauriMock: true,
  });
  try {
    const { page } = remoteSession;
    await openModeFromMoreMenu(page, /远程对比|Remote Compare/i);
    const modal = page.locator('.cd-rem-card[role="dialog"]');
    await modal.waitFor({ state: 'visible' });

    const protoSelect = modal.locator('[data-testid="remote-protocol-select"]');
    await protoSelect.waitFor({ state: 'visible' });
    const options = await protoSelect.locator('option').evaluateAll((els) => els.map((o) => o.value));
    const expectedProtocols = [
      'ftp',
      'ftps',
      'sftp',
      'webdav',
      's3',
      'smb',
      'svn',
      'oneDrive',
      'dropbox',
      'googleDrive',
      'aliyunDrive',
      'baiduNetdisk',
    ];
    for (const expected of expectedProtocols) {
      assert(options.includes(expected), `Remote protocol selector missing "${expected}" (got ${options.join(', ')})`);
    }
    assert(options.length === 12, `Expected 12 remote protocols, got ${options.length}`);

    const portInput = modal.locator('.cd-rem-form input[type="number"]');
    assert((await portInput.inputValue()) === '22', 'Default SFTP port should be 22');

    // v1.9.0: SMB & SVN protocols
    await protoSelect.selectOption('smb');
    assert((await portInput.inputValue()) === '445', 'SMB port should switch to 445');
    await protoSelect.selectOption('svn');
    assert((await portInput.inputValue()) === '3690', 'SVN port should switch to 3690');

    // v1.7.0 + v1.9.0 Cloud Drives: select oneDrive -> OAuth 2.0 panel + token fields appear
    await protoSelect.selectOption('oneDrive');
    await modal.locator('[data-testid="cloud-oauth-panel"]').waitFor({ state: 'visible' });
    await modal.locator('[data-testid="remote-cloud-access-token"]').waitFor({ state: 'visible' });
    await modal.locator('[data-testid="remote-cloud-api-endpoint"]').waitFor({ state: 'visible' });
    await modal.locator('[data-testid="remote-cloud-drive-id"]').waitFor({ state: 'visible' });
    await remoteSession.assertHealthy('Remote Compare modal OneDrive cloud protocol');

    // v1.7.0 Remote-to-Remote Resumable Sync tab
    await modal.locator('[data-testid="btn-r2r-sync-tab"]').click();
    const r2rPanel = modal.locator('[data-testid="r2r-sync-panel"]');
    await r2rPanel.waitFor({ state: 'visible' });
    await r2rPanel.locator('[data-testid="r2r-source-select"]').waitFor({ state: 'visible' });
    await r2rPanel.locator('[data-testid="r2r-target-select"]').waitFor({ state: 'visible' });
    await r2rPanel.locator('[data-testid="r2r-direction-select"]').waitFor({ state: 'visible' });
    await maybeCaptureDesktopScreenshot(page, viewport, 'v170-remote-cloud-r2r.png');
    await remoteSession.assertHealthy('Remote Compare modal R2R sync tab');

    // Switch back to Profiles tab & verify S3 / FTP / SFTP port switching
    await modal.locator('[data-testid="btn-remote-profiles-tab"]').click();
    await protoSelect.waitFor({ state: 'visible' });
    await protoSelect.selectOption('s3');
    assert((await portInput.inputValue()) === '443', 'S3 port should switch to 443');
    assert(
      await modal.locator('.cd-rem-form input[placeholder="my-releases-bucket"]').isVisible(),
      'S3 bucket field should appear when S3 protocol is selected',
    );

    await protoSelect.selectOption('ftp');
    assert((await portInput.inputValue()) === '21', 'FTP port should switch to 21');

    await protoSelect.selectOption('sftp');
    assert((await portInput.inputValue()) === '22', 'SFTP port should switch back to 22');

    // v1.10.0: SFTP ProxyJump & ssh-agent fields
    const proxyJumpInput = modal.locator('[data-testid="input-sftp-proxy-jump"]');
    await proxyJumpInput.waitFor({ state: 'visible' });
    await proxyJumpInput.fill('ops@bastion.internal:22');
    assert(
      (await proxyJumpInput.inputValue()) === 'ops@bastion.internal:22',
      'SFTP ProxyJump input should retain entered bastion host',
    );
    const sshAgentChk = modal.locator('[data-testid="chk-sftp-use-agent"]');
    await sshAgentChk.waitFor({ state: 'visible' });
    await sshAgentChk.check();
    assert(await sshAgentChk.isChecked(), 'SFTP ssh-agent checkbox should toggle on');
    await sshAgentChk.uncheck();

    await remoteSession.assertHealthy('Remote Compare modal');

    // Close modal cleanly
    await modal.locator('.cd-rem-head button').click();
    await modal.waitFor({ state: 'hidden' });
    await remoteSession.assertHealthy('Remote Compare modal closed');
  } finally {
    await remoteSession.dispose();
  }
}

// ---------------------------------------------------------------------------
// Scenario 7: Preferences, Theme & 17-Locale i18n (including RTL Arabic!)
// ---------------------------------------------------------------------------
async function scenarioThemeI18nPreferences({ browser, baseUrl, viewport }) {
  const session = await createCleanPage(browser, baseUrl, viewport);
  const { page } = session;
  try {
    // 7A. Theme switching: Light -> Dark -> Eyecare -> Light
    const getTheme = () => page.evaluate(() => document.documentElement.getAttribute('data-theme'));

    await runPaletteCommand(page, 'theme:light');
    await page.waitForTimeout(80);
    assert((await getTheme()) === 'light', `Expected theme "light", got "${await getTheme()}"`);
    await assertNoHorizontalOverflow(page, 'Theme light');

    await runPaletteCommand(page, 'theme:dark');
    await page.waitForTimeout(80);
    assert((await getTheme()) === 'dark', `Expected theme "dark", got "${await getTheme()}"`);
    await assertNoHorizontalOverflow(page, 'Theme dark');

    await runPaletteCommand(page, 'theme:eyecare');
    await page.waitForTimeout(80);
    assert((await getTheme()) === 'eyecare', `Expected theme "eyecare", got "${await getTheme()}"`);
    await assertNoHorizontalOverflow(page, 'Theme eyecare');

    await runPaletteCommand(page, 'theme:light');
    await page.waitForTimeout(80);
    assert((await getTheme()) === 'light', `Expected theme restored to "light", got "${await getTheme()}"`);

    // 7B. 17-Locale menu & RTL Arabic verification: zh-CN -> en -> ar (dir=rtl) -> zh-CN
    const localeBtn = page.locator('.wb-locale-wrap > button');
    await localeBtn.click();
    const localeMenu = page.locator('.wb-locale-menu');
    await localeMenu.waitFor({ state: 'visible' });
    const localeItemCount = await localeMenu.locator('.wb-locale-item').count();
    assert(localeItemCount === 17, `Expected 17 locales in switcher menu, got ${localeItemCount}`);

    // Select zh-CN
    await localeMenu.locator('.wb-locale-item', { hasText: '简体中文' }).click();
    await page.waitForTimeout(120);
    let docAttrs = await page.evaluate(() => ({
      lang: document.documentElement.getAttribute('lang'),
      dir: document.documentElement.dir,
    }));
    assert(docAttrs.lang === 'zh-CN' && docAttrs.dir === 'ltr', `Expected zh-CN/ltr, got ${JSON.stringify(docAttrs)}`);

    // Switch to en
    await localeBtn.click();
    await localeMenu.waitFor({ state: 'visible' });
    await localeMenu.locator('.wb-locale-item', { hasText: 'English' }).click();
    await page.waitForTimeout(150);
    docAttrs = await page.evaluate(() => ({
      lang: document.documentElement.getAttribute('lang'),
      dir: document.documentElement.dir,
    }));
    assert(docAttrs.lang === 'en' && docAttrs.dir === 'ltr', `Expected en/ltr, got ${JSON.stringify(docAttrs)}`);
    await assertNoHorizontalOverflow(page, 'Locale en');

    // Switch to ar (Arabic) -> verify RTL direction!
    await localeBtn.click();
    await localeMenu.waitFor({ state: 'visible' });
    await localeMenu.locator('.wb-locale-item', { hasText: 'العربية' }).click();
    await page.waitForTimeout(200);
    docAttrs = await page.evaluate(() => ({
      lang: document.documentElement.getAttribute('lang'),
      dir: document.documentElement.dir,
    }));
    assert(docAttrs.lang === 'ar' && docAttrs.dir === 'rtl', `Expected ar/rtl, got ${JSON.stringify(docAttrs)}`);
    await session.assertHealthy('Locale ar (RTL)');

    // Switch back to zh-CN -> verify LTR restored
    await localeBtn.click();
    await localeMenu.waitFor({ state: 'visible' });
    await localeMenu.locator('.wb-locale-item', { hasText: '简体中文' }).click();
    await page.waitForTimeout(150);
    docAttrs = await page.evaluate(() => ({
      lang: document.documentElement.getAttribute('lang'),
      dir: document.documentElement.dir,
    }));
    assert(docAttrs.lang === 'zh-CN' && docAttrs.dir === 'ltr', `Expected zh-CN/ltr restored, got ${JSON.stringify(docAttrs)}`);

    // 7C. Preferences Modal: check all 4 tabs (General + .bak + Diff Palette, Keybindings & Converters, Updates & Integration, Privacy & Terms)
    const prefsBtn = page.locator('.wb-topbar-utils button[aria-label*="偏好"], .wb-topbar-utils button[aria-label*="Preferences"]').first();
    await prefsBtn.click();
    const prefsModal = page.locator('.modal-prefs[role="dialog"]');
    await prefsModal.waitFor({ state: 'visible' });

    const prefTabs = prefsModal.locator('.pref-tabs-bar .pref-tab-btn');
    assert((await prefTabs.count()) === 4, `Expected 4 Preferences tabs, got ${await prefTabs.count()}`);

    // Tab 1: General & Display (including v1.9.0 .bak backup toggle & Diff Highlight Palette)
    assert(await prefsModal.locator('.pref-grid-2 select').first().isVisible(), 'General tab locale/theme selects should be visible');
    const bakToggle = prefsModal.locator('[data-testid="pref-create-bak-on-save"]');
    await bakToggle.waitFor({ state: 'visible' });
    await bakToggle.check();
    assert(await bakToggle.isChecked(), '.bak backup toggle should check cleanly');
    await bakToggle.uncheck();
    await prefsModal.locator('[data-testid="diff-palette-panel"]').waitFor({ state: 'visible' });
    await prefsModal.locator('[data-testid="palette-color-addedBg"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Preferences Tab 1 (General + .bak + Diff Palette)');

    // Tab 2: Keybindings, Custom PDF Renderer Path & File Format Converters (v1.9.0 + v1.10.0)
    await prefsModal.locator('[data-testid="pref-tab-advanced"]').click();
    await page.waitForTimeout(80);
    await prefsModal.locator('[data-testid="keybindings-remapper"]').waitFor({ state: 'visible' });
    await prefsModal.locator('[data-testid="kb-record-nextDiff"]').waitFor({ state: 'visible' });
    const pdfRendererInput = prefsModal.locator('[data-testid="input-pdf-renderer-path"]');
    await pdfRendererInput.waitFor({ state: 'visible' });
    await pdfRendererInput.fill('/usr/local/bin/pdftoppm');
    assert(
      (await pdfRendererInput.inputValue()) === '/usr/local/bin/pdftoppm',
      'Custom PDF Renderer Path input should retain entered path',
    );
    await prefsModal.locator('[data-testid="btn-clear-pdf-renderer"]').click();
    assert((await pdfRendererInput.inputValue()) === '', 'Clear PDF Renderer Path button should reset input');
    await prefsModal.locator('[data-testid="file-converters-panel"]').waitFor({ state: 'visible' });
    await prefsModal.locator('[data-testid="btn-converter-add"]').waitFor({ state: 'visible' });
    await session.assertHealthy('Preferences Tab 2 (Keybindings, PDF Renderer Path & Converters)');

    // Tab 3: Updates & Security (IDE/VCS Wizard + v1.10.0 Offline Enterprise Policy Editor)
    await prefsModal.locator('[data-testid="pref-tab-updates"]').click();
    await page.waitForTimeout(80);
    assert(
      (await prefsModal.locator('[data-testid="pref-tab-updates"]').getAttribute('aria-selected')) === 'true',
      'Updates & Integration tab should become active',
    );
    await prefsModal.locator('[data-testid="ide-vcs-wizard"]').waitFor({ state: 'visible' });
    const policyEditor = prefsModal.locator('[data-testid="enterprise-policy-editor"]');
    await policyEditor.waitFor({ state: 'visible' });
    await policyEditor.locator('[data-testid="policy-org-name"]').fill('Acme IT Security');
    await policyEditor.locator('[data-testid="policy-disable-telemetry"]').check();
    await policyEditor.locator('[data-testid="btn-save-enterprise-policy"]').click();
    await page.waitForTimeout(80);
    await session.assertHealthy('Preferences Tab 3 (Updates, Enterprise Policy Editor & IDE/VCS Wizard)');

    // Tab 4: Privacy & Terms (Legal) + sub-tabs
    await prefTabs.nth(3).click();
    await page.waitForTimeout(80);
    const legalBox = prefsModal.locator('.harmony-legal-box');
    await legalBox.waitFor({ state: 'visible' });
    const legalSubTabs = legalBox.locator('.harmony-legal-tabs button');
    const subTabCount = await legalSubTabs.count();
    assert(subTabCount === 4, `Expected 4 legal sub-tabs (Privacy/Terms/Summary/Notices), got ${subTabCount}`);

    for (let i = 0; i < subTabCount; i++) {
      await legalSubTabs.nth(i).click();
      await page.waitForTimeout(50);
      const legalText = (await legalBox.locator('.harmony-legal-scroll').innerText()).trim();
      assert(legalText.length > 40, `Legal sub-tab #${i} rendered unexpectedly short text (${legalText.length} chars)`);
    }
    await session.assertHealthy('Preferences Tab 4 (Legal & Terms)');

    // Close Preferences cleanly
    await prefsModal.locator('.modal-header button.btn.ghost').click();
    await prefsModal.waitFor({ state: 'hidden' });
    await session.assertHealthy('After closing Preferences');

    // 7D. About Modal: verify v1.7.0 Enterprise Floating Seats & Signed CRL panel renders cleanly
    const aboutBtn = page.locator('.wb-topbar-utils button').last();
    await aboutBtn.click();
    const aboutModal = page.locator('.modal-card[role="dialog"]');
    await aboutModal.waitFor({ state: 'visible' });
    await aboutModal.locator('[data-testid="enterprise-seat-panel"]').waitFor({ state: 'visible' });
    await session.assertHealthy('About Modal (Enterprise Seat Panel)');
    await aboutModal.locator('.modal-header button.btn.ghost').click();
    await aboutModal.waitFor({ state: 'hidden' });
    await session.assertHealthy('After closing About Modal');
  } finally {
    await session.dispose();
  }

  // 7E. Desktop-runtime Preferences Audit Log Viewer Table verification (v1.9.0)
  const desktopPrefsSession = await createCleanPage(browser, baseUrl, viewport, {
    desktopTauriMock: true,
  });
  try {
    const { page } = desktopPrefsSession;
    const prefsBtn = page.locator('.wb-topbar-utils button[aria-label*="偏好"], .wb-topbar-utils button[aria-label*="Preferences"]').first();
    await prefsBtn.click();
    const prefsModal = page.locator('.modal-prefs[role="dialog"]');
    await prefsModal.waitFor({ state: 'visible' });

    await prefsModal.locator('[data-testid="pref-tab-updates"]').click();
    const auditViewer = prefsModal.locator('[data-testid="audit-log-viewer"]');
    await auditViewer.waitFor({ state: 'visible' });
    const auditTable = auditViewer.locator('[data-testid="audit-log-table"]');
    await auditTable.waitFor({ state: 'visible' });
    await page.waitForTimeout(120);
    const auditRows = auditTable.locator('tbody tr');
    assert((await auditRows.count()) >= 2, `Expected >= 2 audit log rows, got ${await auditRows.count()}`);
    assert((await auditTable.innerText()).includes('folder_sync'), 'Audit log table should render folder_sync entry');
    await desktopPrefsSession.assertHealthy('Preferences Desktop Audit Log Table');

    await prefsModal.locator('.modal-header button.btn.ghost').click();
    await prefsModal.waitFor({ state: 'hidden' });
  } finally {
    await desktopPrefsSession.dispose();
  }
}

export const E2E_SCENARIOS = [
  { id: 'home-workbench', name: 'Home Workbench (Quick Start, Sidebar & Demos)', run: scenarioHomeWorkbench },
  { id: 'folder-compare', name: 'Folder Compare (Diff Rows, Pills, Search & Modals)', run: scenarioFolderCompare },
  { id: 'text-compare', name: 'Text Compare (Diff Nav, Rules, Format & Ctrl+K)', run: scenarioTextCompare },
  { id: 'text-merge', name: '3-Way Text Merge (Left/Base/Right/Merged & Conflicts)', run: scenarioTextMerge },
  { id: 'multi-modes', name: 'Table, Picture, Hex & Patch Views (More Modes + Demos)', run: scenarioMultiModes },
  { id: 'git-and-remote', name: 'Git Workbench & Remote Compare Protocol Selector', run: scenarioGitAndRemote },
  { id: 'theme-i18n-prefs', name: 'Preferences (3 Tabs + Legal), Themes & 17-Locale RTL', run: scenarioThemeI18nPreferences },
];

export const E2E_VIEWPORTS = [
  { id: 'desktop', label: '1280x800', width: 1280, height: 800 },
  { id: 'narrow', label: '900x700', width: 900, height: 700 },
];
