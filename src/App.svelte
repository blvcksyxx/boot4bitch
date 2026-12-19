<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke, isTauri } from '@tauri-apps/api/core';
  import { open, save as saveDialog } from '@tauri-apps/plugin-dialog';
  import { listen } from '@tauri-apps/api/event';
  import { en } from './locales/en';
  import { ru } from './locales/ru';

  let selectedFile = $state('');
  let imageInfo = $state<ImageInfo | null>(null);
  let expectedWindowsSha256 = $state('');
  let verifiedWindowsSha256 = $state('');
  let flashPlan = $state<FlashPlanInfo | null>(null);
  let devices = $state<DeviceInfo[]>([]);
  let selectedDevice = $state('');
  let discoveryMessage = $state('');
  let appError = $state('');
  let showFlashConfirm = $state(false);
  let flashConfirmation = $state('');
  let flashActive = $state(false);
  let flashTargetId = $state('');
  let flashProgress = $state<FlashProgress | null>(null);
  let flashSha256 = $state('');
  let showCatalog = $state(false);
  let catalogItems = $state<CatalogItem[]>([]);
  let downloadState = $state<Record<string, { bytesDone: number; totalBytes: number | null; rate: number; active: boolean; result?: string; error?: string }>>({});
  let lang = $state<'en' | 'ru'>(navigator.language.toLowerCase().startsWith('ru') ? 'ru' : 'en');
  let theme = $state<'light' | 'dark'>(window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
  const strings = $derived(lang === 'ru' ? ru : en);

  type DeviceInfo = {
    id: string;
    model: string;
    capacityBytes: number;
    connection: string;
    identity: string;
    safeToOffer: boolean;
    protectionReason: string | null;
    requiresUnmount: boolean;
  };
  type ImageInfo = {
    path: string;
    fileName: string;
    kind: string;
    sizeBytes: number;
    validated: boolean;
    writable: boolean;
    explanation: string;
    windowsImageBytes: number | null;
  };
  type CatalogItem = {
    id: string; name: string; version: string; architecture: string; fileName: string;
    sourceUrl: string; checksumSourceUrl: string; sourcePage: string; expectedSha256: string;
  };
  type DownloadEvent = {
    catalogId: string; progress: { bytesDone: number; totalBytes: number | null; bytesPerSecond: number } | null;
    result: string | null; error: string | null;
  };
  type FlashPlanInfo = {
    strategy: string; targetId: string; targetIdentity: string; requiresUnmount: boolean;
    targetCapacityBytes: number; imageBytes: number;
    supportsBios: boolean; supportsUefi: boolean; confirmationRequired: boolean;
  };
  type FlashProgress = {
    targetId: string; phase: string | null; bytesDone: number | null; totalBytes: number | null;
    bytesPerSecond: number | null; etaSeconds: number | null; sha256: string | null; error: string | null;
  };

  const selectedTarget = $derived(devices.find((device) => device.id === selectedDevice) ?? null);
  const desktop = isTauri();
  const expectedFlashConfirmation = $derived(selectedTarget ? `${selectedTarget.model} (${selectedTarget.capacityBytes})` : '');
  const windowsChecksumReady = $derived(imageInfo?.kind !== 'windows_iso' || verifiedWindowsSha256 === expectedWindowsSha256.trim().toLowerCase());
  const flashPercent = $derived(flashProgress?.bytesDone && flashProgress.totalBytes ? Math.min(100, Math.floor(flashProgress.bytesDone * 100 / flashProgress.totalBytes)) : 0);
  const flashReady = $derived(
    desktop && !flashActive && !!imageInfo?.writable && imageInfo.validated && windowsChecksumReady &&
    !!selectedTarget?.safeToOffer && !!flashPlan &&
    flashPlan.targetId === selectedTarget.id &&
    flashPlan.targetIdentity === selectedTarget.identity &&
    flashPlan.targetCapacityBytes === selectedTarget.capacityBytes &&
    flashPlan.imageBytes === imageInfo.sizeBytes &&
    ['raw_hybrid_iso', 'raw_disk_image', 'windows_installer_fat32'].includes(flashPlan.strategy)
  );

  onMount(() => {
    if (!desktop) {
      discoveryMessage = strings.browserOnly;
      return;
    }
    let active = true;
    const unlisten: Array<() => void> = [];
    void invoke<CatalogItem[]>('download_catalog').then((items) => { if (active) catalogItems = items; });
    for (const eventName of ['download-progress', 'download-complete', 'download-failed']) {
      void listen<DownloadEvent>(eventName, (event) => {
        if (!active) return;
        const detail = event.payload;
        const previous = downloadState[detail.catalogId] ?? { bytesDone: 0, totalBytes: null, rate: 0, active: false };
        downloadState = {
          ...downloadState,
          [detail.catalogId]: {
            bytesDone: detail.progress?.bytesDone ?? previous.bytesDone,
            totalBytes: detail.progress?.totalBytes ?? previous.totalBytes,
            rate: detail.progress?.bytesPerSecond ?? previous.rate,
            active: eventName === 'download-progress',
            result: detail.result ?? previous.result,
            error: detail.error ?? previous.error
          }
        };
      }).then((stop) => { if (active) unlisten.push(stop); else stop(); });
    }
    for (const eventName of ['flash-progress', 'flash-complete', 'flash-failed']) {
      void listen<FlashProgress>(eventName, (event) => {
        if (!active || event.payload.targetId !== flashTargetId) return;
        flashProgress = event.payload;
        if (eventName === 'flash-complete') {
          flashActive = false;
          flashSha256 = event.payload.sha256 ?? '';
        } else if (eventName === 'flash-failed') {
          flashActive = false;
          appError = event.payload.error ?? strings.flashFailed;
        }
      }).then((stop) => { if (active) unlisten.push(stop); else stop(); });
    }
    const refresh = async () => {
      try {
        const found = await invoke<DeviceInfo[]>('list_devices');
        if (!active) return;
        devices = found;
        discoveryMessage = found.length ? '' : (lang === 'ru' ? ru : en).noDevices;
        const refreshedTarget = found.find((device) => device.id === selectedDevice && device.safeToOffer);
        if (!refreshedTarget || (flashPlan && refreshedTarget.identity !== flashPlan.targetIdentity)) {
          selectedDevice = '';
          flashPlan = null;
        }
      } catch (error) {
        if (!active) return;
        discoveryMessage = String(error);
      }
    };
    void refresh();
    const interval = window.setInterval(refresh, 3000);
    return () => { active = false; window.clearInterval(interval); unlisten.forEach((stop) => stop()); };
  });

  function chooseImage(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    selectedFile = input.files?.[0]?.name ?? '';
    imageInfo = null;
    expectedWindowsSha256 = '';
    verifiedWindowsSha256 = '';
  }

  async function browseImage() {
    appError = '';
    if (!desktop) {
      document.getElementById('image-file')?.click();
      return;
    }
    try {
      const path = await open({
        multiple: false,
        filters: [{ name: 'Boot images', extensions: ['iso', 'img', 'raw'] }]
      });
      if (typeof path !== 'string') return;
      imageInfo = await invoke<ImageInfo>('inspect_image', { path });
      expectedWindowsSha256 = '';
      verifiedWindowsSha256 = '';
      selectedFile = imageInfo.fileName;
      await updateFlashPlan();
    } catch (error) {
      appError = String(error);
    }
  }

  async function verifyWindowsIso() {
    if (!desktop || !imageInfo || imageInfo.kind !== 'windows_iso') return;
    verifiedWindowsSha256 = '';
    appError = '';
    try {
      verifiedWindowsSha256 = await invoke<string>('verify_windows_iso_sha256', {
        path: imageInfo.path,
        expectedSha256: expectedWindowsSha256.trim()
      });
      await updateFlashPlan();
    } catch (error) {
      appError = String(error);
    }
  }

  async function updateFlashPlan() {
    flashPlan = null;
    if (!desktop || !imageInfo || !selectedDevice) return;
    try {
      flashPlan = await invoke<FlashPlanInfo>('plan_flash', { imagePath: imageInfo.path, targetId: selectedDevice });
    } catch (error) {
      appError = String(error);
    }
  }

  async function startDownload(item: CatalogItem) {
    appError = '';
    if (!desktop) { appError = strings.downloadsNotDesktop; return; }
    const destination = await saveDialog({
      defaultPath: item.fileName,
      filters: [{ name: 'ISO image', extensions: ['iso'] }]
    });
    if (!destination) return;
    downloadState = { ...downloadState, [item.id]: { bytesDone: 0, totalBytes: null, rate: 0, active: true } };
    try {
      await invoke('start_download', { catalogId: item.id, destination });
    } catch (error) {
      appError = String(error);
      downloadState = { ...downloadState, [item.id]: { ...downloadState[item.id], active: false, error: String(error) } };
    }
  }

  async function cancelDownload(catalogId: string) {
    try { await invoke('cancel_download', { catalogId }); }
    catch (error) { appError = String(error); }
  }

  async function confirmFlash() {
    appError = '';
    if (!desktop || !imageInfo?.writable || !imageInfo.validated || !windowsChecksumReady || !flashPlan || !selectedTarget) return;
    if (flashConfirmation !== expectedFlashConfirmation) {
      appError = strings.confirmationMismatch;
      return;
    }
    const request = {
      targetId: flashPlan.targetId,
      targetIdentity: flashPlan.targetIdentity,
      targetCapacityBytes: flashPlan.targetCapacityBytes,
      imagePath: imageInfo.path,
      confirmation: flashConfirmation,
      expectedSha256: imageInfo.kind === 'windows_iso' ? verifiedWindowsSha256 : null
    };
    showFlashConfirm = false;
    flashActive = true;
    flashTargetId = request.targetId;
    flashSha256 = '';
    flashProgress = {
      targetId: request.targetId,
      phase: 'starting',
      bytesDone: 0,
      totalBytes: flashPlan.imageBytes,
      bytesPerSecond: 0,
      etaSeconds: null,
      sha256: null,
      error: null
    };
    try {
      await invoke('start_flash', { request });
    } catch (error) {
      flashActive = false;
      appError = String(error);
    }
  }

  async function cancelFlash() {
    if (!flashTargetId) return;
    try { await invoke('cancel_flash', { targetId: flashTargetId }); }
    catch (error) { appError = String(error); }
  }

  function formatBytes(bytes: number) {
    if (!Number.isFinite(bytes) || bytes <= 0) return strings.unknownSize;
    const units = ['B', 'KB', 'GB', 'TB'];
    let size = bytes;
    let unit = 0;
    while (size >= 1024 && unit < units.length - 1) { size /= 1024; unit += 1; }
    return `${size.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
  }
</script>

<svelte:head>
  <meta name="color-scheme" content="light dark" />
</svelte:head>

<div class="app-shell" data-theme={theme}>
  <header class="topbar">
    <img class="brand" src={theme === 'dark' ? '/assets/logo-dark.svg' : '/assets/logo-light.svg'} alt="boot4bitch" />
    <div class="top-actions">
      <label class="language-picker"><span class="visually-hidden">{strings.language}</span><select bind:value={lang} aria-label={strings.language}><option value="en">EN</option><option value="ru">RU</option></select></label>
    <button class="theme-button" aria-label={strings.toggleTheme} onclick={() => theme = theme === 'dark' ? 'light' : 'dark'}>
      <span aria-hidden="true">{theme === 'dark' ? '☼' : '◐'}</span>
    </button>
    </div>
  </header>

  <main>
    <section class="intro">
      <p class="eyebrow">{strings.eyebrow}</p>
      <h1>{#each strings.headline.split('\n') as line, i}{line}{#if i === 0}<br />{/if}{/each}</h1>
      <p class="lede">{strings.lede}</p>
      <button class="catalog-link" onclick={() => showCatalog = true}>↓ {strings.catalog}</button>
    </section>

    {#if showCatalog}
    <div class="modal-backdrop">
        <dialog open class="catalog-modal" aria-labelledby="catalog-title">
          <div class="modal-heading"><h2 id="catalog-title">{strings.catalog}</h2><button class="modal-close" aria-label={strings.closeDialog} onclick={() => showCatalog = false}>×</button></div>
          {#if !desktop}<p class="lede">{strings.downloadsNotDesktop}</p>{/if}
          {#each catalogItems as item (item.id)}
            {@const state = downloadState[item.id]}
            <article class="catalog-item">
              <div class="catalog-meta"><strong>{item.name}</strong><span>{item.version} · {item.architecture}</span><small>SHA-256 {item.expectedSha256.slice(0, 12)}…</small></div>
              <a href={item.sourcePage} target="_blank" rel="noreferrer">{strings.officialSource} ↗</a>
              {#if state?.result}<p class="download-state success">{strings.downloadComplete}: {state.result}</p>
              {:else if state?.error}<p class="download-state error">{strings.downloadError}: {state.error}</p>
              {:else if state && state.bytesDone > 0}<p class="download-state">{strings.downloadProgress} · {formatBytes(state.bytesDone)}{state.totalBytes ? ` / ${formatBytes(state.totalBytes)}` : ''} · {formatBytes(state.rate)}/s</p>{/if}
              {#if desktop}
                {#if state?.active}
                  <button class="download-button secondary" onclick={() => cancelDownload(item.id)}>{strings.cancelDownload}</button>
                {:else}
                  <button class="download-button" onclick={() => startDownload(item)}>{strings.download}</button>
                {/if}
              {/if}
            </article>
          {/each}
        </dialog>
      </div>
    {/if}

    {#if showFlashConfirm && selectedTarget && flashPlan}
      <div class="modal-backdrop">
        <dialog open class="catalog-modal" aria-labelledby="flash-confirm-title" aria-modal="true">
          <div class="modal-heading"><h2 id="flash-confirm-title">{strings.flash}</h2><button class="modal-close" aria-label={strings.closeDialog} onclick={() => showFlashConfirm = false}>×</button></div>
          <p>{strings.flashWarning}</p>
          <p><strong>{selectedTarget.model}</strong> · {formatBytes(selectedTarget.capacityBytes)} · {selectedTarget.connection}</p>
          {#if flashPlan.requiresUnmount}<p>{strings.unmountNotice}</p>{/if}
          <label class="confirmation-field">{strings.confirmationLabel}<input bind:value={flashConfirmation} autocomplete="off" spellcheck="false" /></label>
          <div class="modal-actions"><button class="download-button secondary" onclick={() => showFlashConfirm = false}>{strings.closeDialog}</button><button class="download-button" disabled={flashConfirmation !== expectedFlashConfirmation} onclick={confirmFlash}>{strings.flash}</button></div>
        </dialog>
      </div>
    {/if}

    <section class="workspace" aria-label={strings.mediaSetup}>
      <div class="field-group">
        <div class="field-heading"><span class="step">01</span><span>{strings.image}</span></div>
        <input class="hidden-file-input" id="image-file" type="file" accept=".iso,.img,.raw" onchange={chooseImage} tabindex="-1" aria-hidden="true" />
        <button class="dropzone" type="button" disabled={flashActive} onclick={browseImage}>
          <span class="file-icon" aria-hidden="true">↑</span>
          <span class="file-copy"><strong>{selectedFile || strings.chooseImage}</strong><small>{strings.imageTypes}</small></span>
          <span class="browse">{strings.browse}</span>
        </button>
        {#if imageInfo}
          <div class="image-meta" role="status"><span>{formatBytes(imageInfo.sizeBytes)}</span><span>{imageInfo.kind.replaceAll('_', ' ')}</span><span>{imageInfo.validated ? strings.validated : strings.needsValidation}</span>{#if imageInfo.windowsImageBytes}<span>{strings.windowsImageSize}: {formatBytes(imageInfo.windowsImageBytes)}</span>{/if}</div>
          {#if imageInfo.kind === 'windows_iso'}
            <div class="checksum-panel">
              <p>{strings.microsoftIsoHelp} <a href="https://www.microsoft.com/en-us/software-download/windows11" target="_blank" rel="noreferrer">{strings.microsoftDownloadPage}</a></p>
              <label>{strings.expectedSha256}<input bind:value={expectedWindowsSha256} spellcheck="false" autocomplete="off" maxlength="64" oninput={() => verifiedWindowsSha256 = ''} /></label>
              <button class="download-button secondary" disabled={expectedWindowsSha256.trim().length !== 64 || flashActive} onclick={verifyWindowsIso}>{strings.verifyIso}</button>
              {#if verifiedWindowsSha256}<p class="download-state success">{strings.downloadComplete}: {verifiedWindowsSha256}</p>{/if}
            </div>
          {/if}
        {/if}
      </div>

      <div class="field-group">
        <div class="field-heading"><span class="step">02</span><span id="target-label">{strings.target}</span></div>
        {#if devices.filter((device) => device.safeToOffer).length}
          <select class="device-select" disabled={flashActive} bind:value={selectedDevice} onchange={() => { appError = ''; void updateFlashPlan(); }} aria-labelledby="target-label">
            <option value="">{strings.selectDevice}</option>
            {#each devices.filter((device) => device.safeToOffer) as device (device.id)}
              <option value={device.id}>{device.model} · {formatBytes(device.capacityBytes)} · {device.connection}{device.requiresUnmount ? ` · ${strings.willUnmount}` : ''}</option>
            {/each}
          </select>
        {:else}
          <div class="empty-device" aria-labelledby="target-label">
            <span class="drive-icon" aria-hidden="true">▱</span>
            <div><strong>{discoveryMessage || strings.noEligible}</strong><small>{strings.protectedHint}</small></div>
            <span class="status-dot" aria-label={strings.noEligibleDrive}></span>
          </div>
        {/if}
        {#if devices.some((device) => !device.safeToOffer)}
          <details class="protected-list"><summary>{strings.protected} ({devices.filter((device) => !device.safeToOffer).length})</summary>
            {#each devices.filter((device) => !device.safeToOffer) as device (device.id)}
              <p>{device.model} · {formatBytes(device.capacityBytes)} — {device.protectionReason}</p>
            {/each}
          </details>
        {/if}
      </div>

      {#if appError}<div class="error-message" role="alert">{appError}</div>{/if}
      <div class="notice" role="status"><span class="notice-mark">i</span><p>{#if flashPlan}{strings.planReady} {flashPlan.strategy.replaceAll('_', ' ')} · {flashPlan.supportsBios ? strings.bios : ''}{flashPlan.supportsBios && flashPlan.supportsUefi ? ' / ' : ''}{flashPlan.supportsUefi ? strings.uefi : ''}. {#if flashPlan.requiresUnmount}{strings.unmountNotice} {/if}{strings.planSafety}{:else}{imageInfo?.explanation || strings.imageLimit}{/if}</p></div>
      {#if flashActive && flashProgress}
        <div class="flash-progress" role="status" aria-live="polite">
          <div class="progress-heading"><strong>{flashProgress.phase === 'verifying' ? strings.verifyingWrite : strings.flashing}</strong><span>{flashPercent}%</span></div>
          <progress max="100" value={flashPercent} aria-label={strings.flashing}></progress>
          <p>{formatBytes(flashProgress.bytesDone ?? 0)} / {formatBytes(flashProgress.totalBytes ?? 0)} · {formatBytes(flashProgress.bytesPerSecond ?? 0)}/s{flashProgress.etaSeconds ? ` · ${flashProgress.etaSeconds}s` : ''}</p>
          <button class="download-button secondary" onclick={cancelFlash}>{strings.cancelFlash}</button>
        </div>
      {/if}
      {#if flashSha256}<p class="download-state success">{strings.flashComplete} · {strings.writtenHash}: {flashSha256}</p>{/if}
      <button class="flash-button" disabled={!flashReady} onclick={() => { flashConfirmation = ''; showFlashConfirm = true; }}>{strings.flash} <span aria-hidden="true">↗</span></button>
    </section>

    <footer><span>{strings.safe}</span><span class="footer-divider"></span><span>{strings.platforms}</span><span class="version">{strings.status}</span></footer>
  </main>
</div>
