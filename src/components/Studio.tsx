import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open, confirm } from "@tauri-apps/plugin-dialog";
import {
  Maximize,
  Play,
  Square,
  ArrowLeft,
  Circle,
  Volume1,
  Volume2,
  RotateCw,
  Star,
} from "lucide-react";
import { message, t, gb, task, studio, Preferences } from "../workspace";
import type { Device } from "./DeviceCard";

function usePoll<T>(fn: () => Promise<T>, interval: number, deps: unknown[]) {
  const [value, set] = useState<T>();
  const [error, fail] = useState("");
  useEffect(() => {
    let done = false,
      timer = 0;
    async function tick() {
      try {
        const next = await fn();
        if (!done) {
          set(next);
          fail("");
        }
      } catch (e) {
        if (!done) fail(String(e));
      }
      if (!done && interval) timer = window.setTimeout(tick, interval);
    }
    set(undefined);
    tick();
    return () => {
      done = true;
      clearTimeout(timer);
    };
  }, deps);
  return [value, error] as const;
}
export function Screen({ id }: { id: string }) {
  const [rate, setRate] = useState(
    Number(localStorage.getItem("rate:" + id)) || 3,
  );
  const [frame, error] = usePoll(
    () => studio<string>("frame", id),
    1000 / rate,
    [id, rate],
  );
  const angle = useRef(0);
  const start = useRef([0, 0]);
  const input = (cmd: string) => studio("input", id, cmd).catch(message);
  const point = (e: React.PointerEvent<HTMLImageElement>) => {
    const el = e.currentTarget,
      r = el.getBoundingClientRect();
    return [
      Math.round(((e.clientX - r.left) * el.naturalWidth) / r.width),
      Math.round(((e.clientY - r.top) * el.naturalHeight) / r.height),
    ];
  };
  return (
    <div
      className="monitor"
      tabIndex={0}
      onKeyDown={(e) => {
        const code: Record<string, string> = {
          Enter: "ENTER",
          Backspace: "DEL",
          " ": "SPACE",
          ArrowLeft: "DPAD_LEFT",
          ArrowRight: "DPAD_RIGHT",
          ArrowUp: "DPAD_UP",
          ArrowDown: "DPAD_DOWN",
        };
        const key =
          code[e.key] || (/^[a-z0-9]$/i.test(e.key) ? e.key.toUpperCase() : "");
        if (key && !e.metaKey && !e.ctrlKey) {
          e.preventDefault();
          input("keyevent KEYCODE_" + key);
        }
      }}
    >
      {error ||
        (!frame ? (
          t("Connecting…", "Bağlanıyor…")
        ) : (
          <img
            draggable={false}
            alt={id}
            src={"data:image/png;base64," + frame}
            onPointerDown={(e) => {
              e.currentTarget.parentElement?.focus();
              start.current = point(e);
            }}
            onPointerUp={(e) => {
              const [x, y] = point(e),
                [a, b] = start.current;
              input(
                Math.hypot(x - a, y - b) < 15
                  ? "tap " + x + " " + y
                  : ["swipe", a, b, x, y, 300].join(" "),
              );
            }}
          />
        ))}
      <div className="tools">
        <select
          aria-label="Preview FPS limit"
          value={rate}
          onChange={(e) => {
            setRate(Number(e.target.value));
            localStorage.setItem("rate:" + id, e.target.value);
          }}
        >
          {[1, 2, 3, 5, 10, 15, 30].map((n) => (
            <option key={n} value={n}>
              {n} FPS
            </option>
          ))}
        </select>
        {[ArrowLeft, Circle, Square, Volume1, Volume2].map((Icon, i) => (
          <button
            key={i}
            title={["Back", "Home", "Overview", "Volume down", "Volume up"][i]}
            onClick={() => input("keyevent " + [4, 3, 187, 25, 24][i])}
          >
            <Icon />
          </button>
        ))}
        <button
          title="Rotate"
          onClick={() =>
            invoke("adb_shell", {
              id,
              cmd:
                "wm user-rotation lock " +
                (angle.current = (angle.current + 1) % 4),
            }).catch(message)
          }
        >
          <RotateCw />
        </button>
        <button
          title="Fullscreen"
          onClick={(e) =>
            document.fullscreenElement
              ? document.exitFullscreen()
              : e.currentTarget.parentElement?.parentElement?.requestFullscreen()
          }
        >
          <Maximize />
        </button>
      </div>
    </div>
  );
}
export function Metrics({ id }: { id: string }) {
  const series = useRef<number[]>([]);
  const [data, error] = usePoll(
    async () => {
      const d = await studio("stats", id);
      series.current = [...series.current.slice(-39), d.cpu ?? 0];
      return d;
    },
    3500,
    [id],
  );
  return (
    <div className="metrics">
      {error ||
        (!data ? (
          "…"
        ) : (
          <>
            <span>CPU {data.cpu ?? "–"}%</span>
            <svg viewBox="0 0 120 32">
              <polyline
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                points={series.current
                  .map((n, i) => [i * 3, 31 - n * 0.29].join(","))
                  .join(" ")}
              />
            </svg>
            <span>
              RAM {data.ram} / {data.total} MB
            </span>
            <progress max={data.total} value={data.ram} />
          </>
        ))}
    </div>
  );
}
export function Tools({ id }: { id: string }) {
  const [mode, select] = useState("Shell"),
    [query, set] = useState(""),
    [output, show] = useState(""),
    [version, refresh] = useState(0);
  const [log, err] = usePoll(
    () =>
      mode === "Logcat"
        ? studio<string>("log", id)
        : mode === "Apps"
          ? studio<string>("apps", id)
          : Promise.resolve(""),
    mode === "Logcat" ? 2000 : 0,
    [mode, id, version],
  );
  const run = async (fn: Promise<unknown>) => {
    try {
      show(String((await fn) || "OK"));
      refresh((n) => n + 1);
    } catch (e) {
      show(String(e));
    }
  };
  const shell = (cmd: string) => run(invoke("adb_shell", { id, cmd }));
  const lines = (log || "")
    .split("\n")
    .filter((x) => x.toLowerCase().includes(query.toLowerCase()));
  return (
    <section className="desk">
      <div className="tools">
        {["Shell", "Logcat", "Apps", "Clipboard", "Recording"].map((n) => (
          <button
            className={mode === n ? "active" : ""}
            key={n}
            onClick={() => {
              select(n);
              set("");
              show("");
            }}
          >
            {n}
          </button>
        ))}
      </div>
      {mode !== "Recording" && (
        <input
          value={query}
          onChange={(e) => set(e.target.value)}
          placeholder={
            mode === "Shell"
              ? "adb shell …"
              : mode === "Clipboard"
                ? "Text"
                : t("Filter", "Filtrele")
          }
          onKeyDown={(e) => {
            if (e.key === "Enter" && mode === "Shell") shell(query);
          }}
        />
      )}
      <div className="tools">
        {mode === "Shell" && (
          <button disabled={!query} onClick={() => shell(query)}>
            <Play /> {t("Run", "Çalıştır")}
          </button>
        )}
        {mode === "Clipboard" &&
          ["get", "set"].map((direction) => (
            <button
              key={direction}
              onClick={() =>
                run(invoke("clipboard_sync", { id, direction, text: query }))
              }
            >
              {direction}
            </button>
          ))}
        {mode === "Recording" && (
          <>
            <button onClick={() => run(invoke("start_screen_record", { id }))}>
              <Circle /> {t("Record", "Kaydet")}
            </button>
            <button onClick={() => run(invoke("stop_screen_record", { id }))}>
              <Square /> {t("Stop and save", "Durdur ve kaydet")}
            </button>
          </>
        )}
        {mode === "Apps" && (
          <button
            onClick={async () => {
              const apkPath = await open({
                filters: [{ name: "APK", extensions: ["apk"] }],
              });
              if (apkPath) run(invoke("install_apk", { id, apkPath }));
            }}
          >
            {t("Install APK", "APK kur")}
          </button>
        )}
      </div>
      {mode === "Apps" &&
        lines
          .map((x) => x.replace(/^package:/, ""))
          .filter((p) => /^[A-Za-z0-9_.]+$/.test(p))
          .map((p) => (
            <div className="tools" key={p}>
              <strong>{p}</strong>
              <button onClick={() => shell("dumpsys package " + p)}>
                Info
              </button>
              {["clear", "uninstall"].map((op) => (
                <button
                  key={op}
                  onClick={async () => {
                    if (await confirm(op + " " + p + "?"))
                      shell("pm " + op + " " + p);
                  }}
                >
                  {op}
                </button>
              ))}
            </div>
          ))}
      <pre>{err || (mode === "Logcat" ? lines.join("\n") : output)}</pre>
    </section>
  );
}
export function Manage({
  device: d,
  pref,
  refresh,
}: {
  device: Device;
  pref: Preferences;
  refresh: () => void;
}) {
  const [form, set] = useState({ ...pref, name: d.display_name });
  const [hw, edit] = useState<Record<string, number | string>>({});
  const [current, err] = usePoll(() => studio("resources", d.id), 0, [d.id]);
  const [exporting, exportBusy] = useState(false);
  const [snapshot, name] = useState("baseline"),
    [result, show] = useState("");
  const perform = async (p: Promise<unknown>) => {
    try {
      const data = await p;
      show(typeof data === "string" ? data : t("Saved", "Kaydedildi"));
      refresh();
    } catch (e) {
      message(e);
    }
  };
  return (
    <section className="desk">
      <div className="tools">
        {(["name", "group", "tags"] as const).map((k, i) => (
          <label key={k}>
            {[t("Name", "İsim"), t("Group", "Grup"), t("Tags", "Etiketler")][i]}
            <input
              value={form[k] || ""}
              onChange={(e) => set({ ...form, [k]: e.target.value })}
            />
          </label>
        ))}
        <button
          title="Favorite"
          className={form.favorite ? "active" : ""}
          onClick={() => set({ ...form, favorite: !form.favorite })}
        >
          <Star />
        </button>
        <button onClick={() => perform(task("edit", d.id, form))}>
          {t("Save", "Kaydet")}
        </button>
      </div>
      {result && <pre>{result}</pre>}
      <label>
        <span>
          <input
            type="checkbox"
            checked={!!form.automatic}
            onChange={(e) => set({ ...form, automatic: e.target.checked })}
          />{" "}
          {t(
            "Back up on stop and keep the latest three copies",
            "Durdurunca yedekle ve son üç kopyayı sakla",
          )}
        </span>
      </label>
      <h3>{t("Hardware", "Donanım")}</h3>
      {err}
      <div className="hardware">
        {Object.entries({
          "hw.cpu.ncore": "CPU",
          "hw.ramSize": "RAM (MB)",
          "disk.dataPartition.size": "Disk (GB)",
          "hw.lcd.width": "Width",
          "hw.lcd.height": "Height",
          "hw.lcd.density": "DPI",
          "hw.lcd.vsync": "Hz",
        }).map(([k, title]) => (
          <label key={k}>
            {title}
            <input
              type="number"
              value={hw[k] ?? ""}
              placeholder={current?.[k] || "Default"}
              onChange={(e) => edit({ ...hw, [k]: Number(e.target.value) })}
            />
          </label>
        ))}
        <label>
          GPU
          <select
            value={hw["hw.gpu.mode"] ?? current?.["hw.gpu.mode"] ?? "auto"}
            onChange={(e) => edit({ ...hw, "hw.gpu.mode": e.target.value })}
          >
            {["auto", "host", "software", "swiftshader"].map((v) => (
              <option key={v}>{v}</option>
            ))}
          </select>
        </label>
      </div>
      <div className="tools">
        <button
          disabled={!!d.port || !Object.keys(hw).length}
          onClick={() => perform(task("resources", d.id, hw))}
        >
          {t("Apply hardware", "Donanımı uygula")}
        </button>
        <button
          disabled={!!d.port}
          onClick={async () => {
            const path = await open({ directory: true });
            if (path) {
              exportBusy(true);
              await perform(task("export", d.id, { path }));
              exportBusy(false);
            }
          }}
        >
          {t("Export backup", "Yedek al")}
        </button>
        {!!d.port &&
          t(
            "Stop before editing hardware or exporting",
            "Donanım ve yedek için durdur",
          )}
      </div>
      {exporting && (
        <div className="tools">
          <progress />
          <button onClick={() => studio("cancel")}>
            {t("Cancel export", "Yedeği iptal et")}
          </button>
        </div>
      )}
      <h3>Snapshots</h3>
      <div className="tools">
        <input value={snapshot} onChange={(e) => name(e.target.value)} />
        {["list", "save", "load", "delete"].map((action) => (
          <button
            key={action}
            disabled={d.status !== "running"}
            onClick={async () => {
              if (
                action === "list" ||
                (await confirm(action + " " + snapshot + "?"))
              )
                perform(task("snapshot", d.id, { name: snapshot, action }));
            }}
          >
            {action}
          </button>
        ))}
      </div>
    </section>
  );
}
export function Library({
  refresh,
  settings,
}: {
  refresh: () => void;
  settings: () => void;
}) {
  const install = async (pkg: string) => {
    if (
      await confirm(
        t(
          "Install or update and accept the Android SDK license terms?",
          "Kurulum veya güncelleme yapılsın ve Android SDK lisans koşulları kabul edilsin mi?",
        ) +
          "\n" +
          pkg,
      )
    )
      await run(invoke("install_system_image_cmd", { package: pkg }));
  };
  const [version, bump] = useState(0),
    [name, set] = useState(""),
    [path, pick] = useState(""),
    [progress, report] = useState("");
  const [info, err] = usePoll(() => studio("info"), 0, [version]);
  const [storage, e] = usePoll(() => studio<any[]>("storage"), 0, [version]);
  const [backups] = usePoll(() => studio<string[]>("backups"), 0, [version]);
  const [images, issue] = usePoll(() => studio<any[]>("images"), 0, [version]);
  const [config] = usePoll(() => invoke<any>("get_config"), 0, [version]);
  const [history] = usePoll(() => studio<string[]>("history"), 5000, []);
  const run = async (p: Promise<unknown>) => {
    const timer = setInterval(
      () => studio("progress").then((n) => report(gb(n))),
      700,
    );
    report("…");
    try {
      await p;
      refresh();
      bump((n) => n + 1);
      message("OK");
    } catch (e) {
      message(e);
    } finally {
      clearInterval(timer);
      report("");
    }
  };
  return (
    <section className="desk">
      {info && (!info.sdk || !info.emulator || !info.adb) && (
        <aside className="welcome">
          <h2>{t("Set up Android", "Android kurulumu")}</h2>
          <ol>
            <li>
              {t(
                "Choose an SDK with command-line tools installed in Settings.",
                "Ayarlardan komut satırı araçları kurulu SDK klasörünü seç.",
              )}
            </li>
            <li>
              {t(
                "Install platform-tools and emulator below.",
                "Aşağıdan platform-tools ve emulator paketlerini kur.",
              )}
            </li>
            <li>
              {t(
                "Select New device to download an Android image.",
                "Android imajını indirmek için Yeni cihaz seç.",
              )}
            </li>
          </ol>
        </aside>
      )}
      <h2>{t("Workspace", "Çalışma alanı")}</h2>
      {err || issue || e}
      {progress && (
        <div className="tools">
          {progress}
          <button onClick={() => studio("cancel")}>
            {t("Cancel copy", "Kopyalamayı iptal et")}
          </button>
        </div>
      )}
      {info && (
        <>
          <div className="tools">
            <button onClick={settings}>
              {t("Configure SDK", "SDK ayarları")}
            </button>
            <span>
              {info.abi} · {gb(info.free)} {t("free", "boş")}
            </span>
          </div>
          {info.repairTools && (
            <div className="tools">
              <button
                disabled={!!progress}
                onClick={() => run(studio("repair_tools"))}
              >
                {t("Repair SDK layout", "SDK klasörlerini düzelt")}
              </button>
              {t(
                "Copy unpacked tools into cmdline-tools/latest and keep the originals.",
                "Araçları cmdline-tools/latest altına kopyala ve orijinalleri koru.",
              )}
            </div>
          )}
          {!info.sdk && (
            <div className="tools">
              <button
                onClick={async () => {
                  const source = await open({
                    directory: true,
                    title: t(
                      "Unpacked command-line tools folder (contains bin and lib)",
                      "Açılmış komut satırı araçları klasörü (bin ve lib içeren)",
                    ),
                  });
                  if (!source) return;
                  const dest = await open({
                    directory: true,
                    title: t("Choose SDK root", "SDK ana klasörünü seç"),
                  });
                  if (!dest) return;
                  await run(
                    studio("bootstrap", "", { source, dest }).then(() =>
                      invoke("set_sdk_path", { path: dest }),
                    ),
                  );
                }}
              >
                {t(
                  "Install command-line tools from folder",
                  "Komut satırı araçlarını klasörden kur",
                )}
              </button>
              <p>
                {t(
                  "Select the Android SDK directory containing command-line tools.",
                  "Android komut satırı araçlarının bulunduğu SDK dizinini seç.",
                )}
              </p>
            </div>
          )}
          <div className="tools">
            {["platform-tools", "emulator"].map((pkg, i) => (
              <button
                key={pkg}
                disabled={!info.sdk}
                onClick={() => install(pkg)}
              >
                {info[i ? "emulator" : "adb"]
                  ? t("Update", "Güncelle")
                  : t("Install", "Kur")}{" "}
                {pkg}
              </button>
            ))}
          </div>
          {images?.map((x) => (
            <div className="tools" key={x.package}>
              <strong>{x.package}</strong>
              {gb(x.size)}
              <button onClick={() => install(x.package)}>
                {t("Update", "Güncelle")}
              </button>
              <button
                onClick={async () => {
                  if (await confirm("Uninstall " + x.package + "?"))
                    run(studio("uninstall", "", x.package));
                }}
              >
                {t("Uninstall", "Kaldır")}
              </button>
            </div>
          ))}
          <h3>REST API · {info.api ? "Online" : "Offline"}</h3>
          <div className="tools">
            <button
              onClick={() =>
                run(
                  invoke(info.api ? "stop_api_server" : "start_api_server", {
                    port: config?.api_server_port,
                  }),
                )
              }
            >
              {info.api ? "Stop" : "Start"} API
            </button>
            <button
              onClick={() =>
                navigator.clipboard
                  .writeText(config.api_token)
                  .then(() => message("Copied"))
                  .catch(message)
              }
            >
              {t("Copy token", "Anahtarı kopyala")}
            </button>
            <details>
              <summary>Token</summary>
              <code>{config?.api_token}</code>
            </details>
          </div>
          <h3>{t("Storage & recovery", "Depolama ve kurtarma")}</h3>
          <small>{info.library}</small>
          <div className="tools">
            <button
              onClick={async () => {
                const p = await open({
                  filters: [{ name: "Backup", extensions: ["gz"] }],
                });
                if (p) pick(p);
              }}
            >
              {t("Open backup", "Yedek aç")}
            </button>
            <button
              onClick={async () => {
                const p = await open({ directory: true });
                if (p) pick(p);
              }}
            >
              Android Studio AVD
            </button>
            <button
              onClick={async () => {
                if (
                  await confirm(
                    t(
                      "Permanently empty device trash?",
                      "Çöp kutusu kalıcı olarak boşaltılsın mı?",
                    ),
                  )
                )
                  run(studio("purge"));
              }}
            >
              {t("Empty trash", "Çöpü boşalt")}
            </button>
          </div>
          {path && (
            <>
              <small>{path}</small>
              <div className="tools">
                <input
                  placeholder="New name"
                  value={name}
                  onChange={(e) => set(e.target.value)}
                />
                <button
                  disabled={!name}
                  onClick={() => run(task("import", "", { name, path }))}
                >
                  {t("Import copy", "Kopya içe aktar")}
                </button>
              </div>
            </>
          )}
          {backups?.map((p) => (
            <div className="tools" key={p}>
              <strong>{p.split(/[\\/]/).pop()}</strong>
              <button
                onClick={() => {
                  pick(p);
                  set("");
                }}
              >
                {t("Restore backup", "Yedeği geri yükle")}
              </button>
            </div>
          ))}
          {storage?.map((x) => (
            <div key={x.path} className="tools">
              <strong>{x.name}</strong>
              {gb(x.size)}
              {x.local && !x.managed && (
                <button onClick={() => run(task("recover", x.name))}>
                  {t("Register", "Kaydet")}
                </button>
              )}
              {!x.managed && (
                <button
                  onClick={() => {
                    pick(x.path);
                    set(x.name.replace(/\.avd$/, ""));
                  }}
                >
                  {x.trash ? t("Recover", "Kurtar") : t("Import", "İçe aktar")}
                </button>
              )}
            </div>
          ))}
          {info.signed && (
            <button
              onClick={() =>
                invoke<string>("upgrade", { install: false })
                  .then(async (version) => {
                    if (version && (await confirm("Install " + version + "?")))
                      run(invoke("upgrade", { install: true }));
                    else if (!version) message("Up to date");
                  })
                  .catch(message)
              }
            >
              {t("Check updates", "Güncellemeleri denetle")}
            </button>
          )}
        </>
      )}
      <h3>{t("Activity", "İşlem geçmişi")}</h3>
      <pre>{history?.join("\n")}</pre>
    </section>
  );
}

export function Gallery({ id }: { id: string }) {
  const [items, err] = usePoll(() => studio<any[]>("gallery", id), 0, [id]);
  const [preview, show] = useState("");
  return (
    <section className="desk">
      <h3>{t("Captures", "Medya")}</h3>
      {err ||
        (!items?.length
          ? t(
              "Screenshots and recordings appear here.",
              "Ekran görüntüleri ve kayıtlar burada görünür.",
            )
          : items.map((item) => (
              <div key={item.path} className="tools">
                <strong>{item.file}</strong>
                {Math.ceil(item.size / 1024)} KB
                {item.file.endsWith(".png") && (
                  <button
                    onClick={() =>
                      studio<string>("preview", id, item.file)
                        .then(show)
                        .catch(message)
                    }
                  >
                    {t("View", "Aç")}
                  </button>
                )}
                <button
                  onClick={() =>
                    navigator.clipboard
                      .writeText(item.path)
                      .then(() => message(t("Path copied", "Yol kopyalandı")))
                      .catch(message)
                  }
                >
                  {t("Copy path", "Yolu kopyala")}
                </button>
              </div>
            )))}
      {preview && (
        <div className="modal-overlay" onClick={() => show("")}>
          <img
            alt={id}
            style={{ maxWidth: "90vw", maxHeight: "90vh" }}
            src={"data:image/png;base64," + preview}
          />
        </div>
      )}
    </section>
  );
}
