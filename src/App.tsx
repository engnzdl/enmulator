import React, { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import DeviceCard, { Device } from "./components/DeviceCard";
import CreateWizard from "./components/CreateWizard";
import QuickActions from "./components/QuickActions";
import ProxyCard from "./components/ProxyCard";
import FileExplorer from "./components/FileExplorer";
import SettingsPanel from "./components/SettingsPanel";
import DeviceIdentityPanel from "./components/DeviceIdentityPanel";
import {
  Gallery,
  Library,
  Manage,
  Tools,
  Screen,
  Metrics,
} from "./components/Studio";
import { studio, task, t, tr, Preferences, unique, message } from "./workspace";
import {
  Settings,
  LayoutGrid,
  List,
  Smartphone,
  SunMoon,
  Plus,
  Search,
  Box,
  Layers,
  Terminal,
  Monitor,
  SlidersHorizontal,
  Images,
} from "lucide-react";
import { confirm, open } from "@tauri-apps/plugin-dialog";
export default function App() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string | null>(null);
  const [wizardOpen, setWizardOpen] = useState(false);
  const [fileExplorerDeviceId, setFileExplorerDeviceId] = useState<
    string | null
  >(null);
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [globalError, setGlobalError] = useState<string | null>(null);

  const [pref, prefs] = useState<Record<string, Preferences>>({});
  const [sdkRevision, refreshSdk] = useState(0);
  const [page, go] = useState("devices");
  const [tab, view] = useState(0);
  const [query, filter] = useState("");
  const [status, only] = useState("");
  const [theme, paint] = useState(localStorage.theme || "dark");
  const [job, busy] = useState("");
  const [queue, setQueue] = useState<string[]>([]);
  const cancel = React.useRef(false);
  const timer = React.useRef(0);
  const showError = (msg: string) => {
    setGlobalError(msg);
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setGlobalError(null), 8500);
  };
  const loadDevices = useCallback(async () => {
    try {
      const list = await invoke<Device[]>("list_devices");
      setDevices(list);
      prefs(await studio("preferences"));
    } catch (e) {
      showError(String(e));
    }
  }, []);

  useEffect(() => {
    loadDevices();
    studio("info")
      .then((i) => {
        if (!i.sdk || !i.adb || !i.emulator) go("workspace");
        if (
          i.signed &&
          Date.now() - Number(localStorage.lastUpdate || 0) > 86400000
        ) {
          localStorage.lastUpdate = Date.now();
          invoke<string>("upgrade", { install: false })
            .then(async (v) => {
              if (
                v &&
                (await confirm(
                  t("Install update ", "Güncelleme kurulsun mu? ") + v,
                ))
              )
                await invoke("upgrade", { install: true });
            })
            .catch(message);
        }
      })
      .catch(message);
    const interval = setInterval(loadDevices, 3000);
    let dispose: (() => void) | undefined,
      closed = false;
    if (
      "__TAURI_INTERNALS__" in window &&
      "transformCallback" in (window as any).__TAURI_INTERNALS__
    ) {
      import("@tauri-apps/api/webview")
        .then(({ getCurrentWebview }) =>
          getCurrentWebview().onDragDropEvent((e) => {
            if (e.payload.type !== "drop") return;
            const point = e.payload.position;
            const card = document
              .elementFromPoint(
                point.x / devicePixelRatio,
                point.y / devicePixelRatio,
              )
              ?.closest<HTMLElement>("[data-device]");
            const id = card?.dataset.device,
              apk = e.payload.paths.find((p) =>
                p.toLowerCase().endsWith(".apk"),
              );
            if (id && apk) handleDropApk(id, apk);
          }),
        )
        .then((fn) => {
          if (closed) fn();
          else dispose = fn;
        })
        .catch(message);
    }
    const feedback = (e: Event) => showError((e as CustomEvent).detail);
    const shortcuts = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey) {
        if (e.key === "n") {
          e.preventDefault();
          setWizardOpen(true);
        }
        if (e.key === ",") {
          e.preventDefault();
          setSettingsOpen(true);
        }
        if (e.key === "f") {
          e.preventDefault();
          document.querySelector<HTMLInputElement>("#search")?.focus();
        }
      }
    };
    window.addEventListener("feedback", feedback);
    window.addEventListener("keydown", shortcuts);
    return () => {
      closed = true;
      dispose?.();
      clearInterval(interval);
      window.removeEventListener("feedback", feedback);
      window.removeEventListener("keydown", shortcuts);
    };
  }, [loadDevices]);
  const visible = devices
    .filter(
      (d) =>
        (!status || d.status === status) &&
        [
          d.display_name,
          d.fingerprint_profile,
          pref[d.id]?.group,
          pref[d.id]?.tags,
        ]
          .join(" ")
          .toLowerCase()
          .includes(query.toLowerCase()),
    )
    .sort(
      (a, b) =>
        Number(!!pref[b.id]?.favorite) - Number(!!pref[a.id]?.favorite) ||
        Number(!!b.port) - Number(!!a.port) ||
        a.display_name.localeCompare(b.display_name),
    );
  // Keep selection valid: auto-select first device when selection is empty or stale
  useEffect(() => {
    if (devices.length === 0) {
      setSelectedDeviceId(null);
      return;
    }
    const exists = devices.find((d) => d.id === selectedDeviceId);
    if (!exists) {
      setSelectedDeviceId(devices[0].id);
    }
  }, [devices, selectedDeviceId]);

  const selectedDevice = devices.find((d) => d.id === selectedDeviceId) ?? null;

  const batch = async (op: string, ids = Array.from(selectedIds)) => {
    if (job || !ids.length) return;
    if (
      op === "delete" &&
      !(await confirm(
        t("Move to trash? ", "Çöpe taşınsın mı? ") + ids.join(", "),
      ))
    )
      return;
    const apkPath =
      op === "apk"
        ? await open({ filters: [{ name: "APK", extensions: ["apk"] }] })
        : null;
    if (op === "apk" && !apkPath) return;
    cancel.current = false;
    const errors: string[] = [];
    const names = devices.map((d) => d.display_name);
    for (const [i, id] of ids.entries()) {
      if (cancel.current) break;
      busy(op + " · " + (i + 1) + " / " + ids.length);
      setQueue(ids.slice(i));
      try {
        if (op === "apk") await invoke("install_apk", { id, apkPath });
        else {
          const name = unique(
            devices.find((d) => d.id === id)?.display_name || id,
            names,
          );
          names.push(name);
          await task(op, id, op === "clone" ? { name } : null);
        }
      } catch (e) {
        errors.push(id + " · " + String(e));
      }
    }
    busy("");
    setQueue([]);
    setSelectedIds(new Set());
    setSelectMode(false);
    if (errors.length) showError(errors.join(" / "));
    else if (!cancel.current)
      showError(t("Completed", "Tamamlandı") + " · " + ids.length);
    await loadDevices();
  };
  const handleStart = (id: string) => batch("start", [id]);
  const handleStop = (id: string) => batch("stop", [id]);
  const handleDelete = (id: string) => batch("delete", [id]);
  const handleClone = (id: string) => batch("clone", [id]);
  const handleRootToggle = async (id: string): Promise<boolean> => {
    let ok = false;
    try {
      await invoke<string>("toggle_root", { id });
      ok = true;
    } catch (e: any) {
      showError(`Root toggle failed: ${e?.message ?? String(e)}`);
    }
    await loadDevices();
    return ok;
  };

  const handleWritableToggle = async (id: string): Promise<boolean> => {
    let ok = false;
    try {
      await invoke<string>("toggle_writable_system", { id });
      ok = true;
    } catch (e: any) {
      showError(`System disk toggle failed: ${e?.message ?? String(e)}`);
    }
    await loadDevices();
    return ok;
  };

  const handleDropApk = async (id: string, apkPath: string) => {
    try {
      await invoke("install_apk", { id, apkPath });
      message(t("Installed", "Kuruldu"));
      await loadDevices();
    } catch (e) {
      showError(String(e));
    }
  };

  const handleCreate = async () => {
    setWizardOpen(false);
    go("devices");
    await loadDevices();
  };

  const toggleSelect = (id: string, checked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  const toggleSelectMode = () => {
    setSelectMode((prev) => !prev);
    setSelectedIds(new Set());
  };

  const selectedList = [...selectedIds];

  return (
    <div className="app" data-theme={theme}>
      <header className="app-header">
        <div className="app-header-brand">
          <img src="/icon-32.png" alt="" className="app-header-logo" />
          <h1>Enmulator</h1>
          <small>1.0</small>
        </div>
        <div className="tools nav">
          {[List, LayoutGrid, Box].map((Icon, i) => (
            <button
              key={i}
              className={
                page === ["devices", "grid", "workspace"][i] ? "active" : ""
              }
              onClick={() => go(["devices", "grid", "workspace"][i])}
            >
              <Icon />
              {
                [
                  t("Devices", "Cihazlar"),
                  t("Grid", "Izgara"),
                  t("Workspace", "Çalışma alanı"),
                ][i]
              }
            </button>
          ))}
        </div>
        <div className="tools">
          <button
            onClick={() => {
              localStorage.lang = tr ? "en" : "tr";
              location.reload();
            }}
          >
            {tr ? "EN" : "TR"}
          </button>
          <button
            title="Theme"
            onClick={() =>
              paint((localStorage.theme = theme === "dark" ? "light" : "dark"))
            }
          >
            <SunMoon />
          </button>
          <button title="Settings" onClick={() => setSettingsOpen(true)}>
            <Settings />
          </button>
          <button className="btn-primary" onClick={() => setWizardOpen(true)}>
            <Plus />
            {t("New device", "Yeni cihaz")}
          </button>
        </div>
      </header>
      {job && (
        <div className="tools job">
          {job} · {queue.join(", ")}
          <button
            onClick={() => {
              cancel.current = true;
              studio("cancel");
            }}
          >
            {t("Cancel", "İptal")}
          </button>
        </div>
      )}
      {/* ── Global Error Toast ── */}
      {globalError && (
        <div
          className="global-error-toast"
          onClick={() => setGlobalError(null)}
        >
          ⚠ {globalError}
        </div>
      )}

      {/* ── Content: Sidebar + Panel ── */}
      <div className="app-content">
        {/* ── Left Sidebar ── */}
        <aside className="app-sidebar">
          <div className="sidebar-header">
            <h2>
              {devices.filter((d) => d.port).length} / {devices.length}{" "}
              {t("active", "aktif")}
            </h2>
            <button className="btn-ghost" onClick={toggleSelectMode}>
              {selectMode ? t("Cancel", "İptal") : t("Select", "Seç")}
            </button>
          </div>
          <div className="tools search">
            <Search />
            <input
              id="search"
              placeholder={t("Search devices, tags…", "Cihaz, etiket ara…")}
              value={query}
              onChange={(e) => filter(e.target.value)}
            />
            <select
              aria-label="Status"
              value={status}
              onChange={(e) => only(e.target.value)}
            >
              <option value="">{t("All", "Tümü")}</option>
              {Array.from(new Set(devices.map((d) => d.status))).map((x) => (
                <option key={x}>{x}</option>
              ))}
            </select>
          </div>
          <div className="sidebar-device-list">
            {devices.length === 0 ? (
              <div className="sidebar-empty">
                <div className="sidebar-empty-icon">
                  <Smartphone />
                </div>
                <p>{t("Your library is empty.", "Henüz cihaz yok.")}</p>
              </div>
            ) : visible.length === 0 ? (
              <div className="sidebar-empty">
                {t("No matching devices", "Eşleşen cihaz yok")}
              </div>
            ) : (
              visible.map((d) => (
                <DeviceCard
                  key={d.id}
                  device={{
                    ...d,
                    display_name:
                      (pref[d.id]?.favorite ? "★ " : "") + d.display_name,
                  }}
                  onStart={handleStart}
                  onStop={handleStop}
                  onDelete={handleDelete}
                  onClone={handleClone}
                  onDropApk={handleDropApk}
                  selectMode={selectMode}
                  selected={selectedIds.has(d.id)}
                  isActive={d.id === selectedDeviceId}
                  onSelect={toggleSelect}
                  onClick={() => {
                    if (!selectMode) {
                      setSelectedDeviceId(d.id);
                      go("devices");
                    } else toggleSelect(d.id, !selectedIds.has(d.id));
                  }}
                />
              ))
            )}
          </div>

          {/* Batch toolbar */}
          {selectedList.length > 0 && (
            <div className="sidebar-batch-toolbar">
              <span className="batch-count-badge">
                {selectedList.length} selected
              </span>
              {["start", "stop", "clone", "apk", "delete"].map((op) => (
                <button
                  key={op}
                  className="btn-batch"
                  onClick={() => batch(op)}
                >
                  {op}
                </button>
              ))}
            </div>
          )}
        </aside>

        {/* ── Right Panel ── */}
        <main className="app-panel">
          {page === "workspace" ? (
            <div className="panel-device">
              <Library
                key={sdkRevision}
                refresh={loadDevices}
                settings={() => setSettingsOpen(true)}
              />
            </div>
          ) : page === "grid" ? (
            <div className="grid">
              {visible.length === 0 && (
                <p>{t("No matching devices", "Eşleşen cihaz yok")}</p>
              )}
              {visible.map((d) => (
                <article key={d.id}>
                  <div className="tools">
                    <button
                      onClick={() => {
                        setSelectedDeviceId(d.id);
                        go("devices");
                      }}
                    >
                      {d.display_name}
                    </button>
                    <button
                      onClick={() =>
                        d.port ? handleStop(d.id) : handleStart(d.id)
                      }
                    >
                      {d.port ? "Stop" : "Start"}
                    </button>
                  </div>
                  {d.status === "running" ? (
                    <Screen id={d.id} />
                  ) : (
                    <p>{d.status}</p>
                  )}
                </article>
              ))}
            </div>
          ) : !selectedDevice ? (
            <div className="panel-empty">
              <Layers size={64} />
              <h3>{t("Create your first device", "İlk cihazını oluştur")}</h3>
              <button
                className="btn-primary"
                onClick={() => setWizardOpen(true)}
              >
                {t("New device", "Yeni cihaz")}
              </button>
              <button className="btn-ghost" onClick={() => go("workspace")}>
                {t("Import a device or backup", "Cihaz veya yedek içe aktar")}
              </button>
            </div>
          ) : (
            <div className="panel-device animate-in" key={selectedDevice.id}>
              {/* Device Hero */}
              <div className="panel-device-hero">
                <div className="panel-device-icon">
                  <Smartphone />
                </div>
                <div className="panel-device-info">
                  <div className="panel-device-name">
                    {selectedDevice.display_name}
                    <span
                      className={`status-badge ${selectedDevice.status === "running" ? "running" : "stopped"}`}
                    >
                      <span className="status-badge-dot" />
                      {selectedDevice.status}
                    </span>
                  </div>
                  <div className="panel-device-meta">
                    <span>
                      {selectedDevice.fingerprint_profile ||
                        selectedDevice.profile ||
                        "custom"}
                    </span>
                    <span>
                      Android{" "}
                      {(() => {
                        const v: Record<number, string> = {
                          35: "15",
                          34: "14",
                          33: "13",
                          32: "12L",
                          31: "12",
                          30: "11",
                          29: "10",
                          28: "9",
                        };
                        const ver = v[selectedDevice.api_level];
                        return ver
                          ? `${ver} (API ${selectedDevice.api_level})`
                          : `API ${selectedDevice.api_level}`;
                      })()}
                    </span>
                    <span>Port {selectedDevice.port || "-"}</span>
                    {selectedDevice.root_enabled && <span>rooted</span>}
                    {selectedDevice.writable_system && <span>system rw</span>}
                  </div>
                </div>
                <div className="panel-device-actions">
                  {selectedDevice.port ? (
                    <button
                      className="btn-secondary"
                      onClick={() => handleStop(selectedDevice.id)}
                    >
                      {t("Stop", "Durdur")}
                    </button>
                  ) : (
                    <button
                      className="btn-primary"
                      onClick={() => handleStart(selectedDevice.id)}
                    >
                      {t("Start", "Başlat")}
                    </button>
                  )}
                  <button
                    className="btn-secondary"
                    disabled={!!selectedDevice.port}
                    onClick={() => handleClone(selectedDevice.id)}
                  >
                    {t("Clone", "Klonla")}
                  </button>
                  <button
                    className="btn-danger"
                    disabled={!!selectedDevice.port}
                    onClick={() => handleDelete(selectedDevice.id)}
                  >
                    {t("Delete", "Sil")}
                  </button>
                </div>
              </div>
              {["starting", "booting", "stopping"].includes(
                selectedDevice.status,
              ) && <progress />}
              {selectedDevice.status === "running" && (
                <Metrics id={selectedDevice.id} />
              )}
              <div className="tools tabs">
                {[Layers, SlidersHorizontal, Monitor, Terminal, Images].map(
                  (Icon, i) => (
                    <button
                      key={i}
                      onClick={() => view(i)}
                      className={tab === i ? "active" : ""}
                    >
                      <Icon />
                      {
                        [
                          t("Overview", "Genel"),
                          t("Manage", "Yönet"),
                          t("Display", "Ekran"),
                          t("Developer", "Geliştirici"),
                          t("Captures", "Medya"),
                        ][i]
                      }
                    </button>
                  ),
                )}
              </div>
              {tab === 4 ? (
                <Gallery id={selectedDevice.id} />
              ) : tab === 1 ? (
                <Manage
                  device={selectedDevice}
                  pref={pref[selectedDevice.id] || {}}
                  refresh={loadDevices}
                />
              ) : tab > 1 ? (
                selectedDevice.status !== "running" ? (
                  <p>
                    {t(
                      "Start the device to continue.",
                      "Devam etmek için cihazı başlat.",
                    )}
                  </p>
                ) : tab === 2 ? (
                  <Screen id={selectedDevice.id} />
                ) : (
                  <Tools id={selectedDevice.id} />
                )
              ) : (
                <>
                  <div className="panel-section">
                    <div className="panel-section-title">
                      {t("Quick Actions", "Hızlı işlemler")}
                    </div>
                    <fieldset
                      disabled={selectedDevice.status !== "running"}
                      style={{ border: 0 }}
                    >
                      <QuickActions
                        device_id={selectedDevice.id}
                        device_port={selectedDevice.port || undefined}
                        onOpenFiles={() =>
                          setFileExplorerDeviceId(selectedDevice.id)
                        }
                        rootEnabled={selectedDevice.root_enabled}
                        writableSystem={selectedDevice.writable_system}
                        onRootToggle={() => handleRootToggle(selectedDevice.id)}
                        onWritableToggle={() =>
                          handleWritableToggle(selectedDevice.id)
                        }
                      />
                    </fieldset>
                  </div>

                  {/* Device Identity Section */}
                  <div className="panel-section">
                    <div className="panel-section-title">
                      {t("Device Identity", "Cihaz kimliği")}
                    </div>
                    <DeviceIdentityPanel
                      device_id={selectedDevice.id}
                      device_status={selectedDevice.status}
                      current_profile={
                        selectedDevice.fingerprint_profile ?? undefined
                      }
                    />
                  </div>

                  {/* Proxy Section */}
                  <div className="panel-section">
                    <div className="panel-section-title">Proxy</div>
                    <ProxyCard
                      device_id={selectedDevice.id}
                      rootEnabled={selectedDevice.root_enabled}
                    />
                  </div>
                </>
              )}{" "}
            </div>
          )}
        </main>
      </div>

      {/* ── Modals ── */}
      <CreateWizard
        isOpen={wizardOpen}
        onClose={() => setWizardOpen(false)}
        onCreated={handleCreate}
        onRepaired={() => refreshSdk((n) => n + 1)}
        onSetup={() => {
          setWizardOpen(false);
          go("workspace");
        }}
      />

      {fileExplorerDeviceId && (
        <FileExplorer
          device_id={fileExplorerDeviceId}
          onClose={() => setFileExplorerDeviceId(null)}
        />
      )}

      {settingsOpen && (
        <SettingsPanel
          onClose={() => {
            setSettingsOpen(false);
            if (page === "workspace") go("devices");
          }}
        />
      )}
    </div>
  );
}
