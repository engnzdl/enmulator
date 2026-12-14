import { t } from "../workspace";
import { studio } from "../workspace";
import { confirm } from "@tauri-apps/plugin-dialog";
import { useState, useEffect, useMemo, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

interface SystemImage {
  api_level: number;
  abi: string;
  tag: string;
  description: string;
  installed: boolean;
}

interface FingerprintProfile {
  name: string;
  brand: string;
  model: string;
  manufacturer: string;
  device: string;
  fingerprint: string;
  dpi: number;
  resolution_w: number;
  resolution_h: number;
  // Identity / SIM — optional, filled in by the user or left empty
  imei?: string;
  imei2?: string;
  meid?: string;
  phone_number?: string;
  sim_operator?: string;
  sim_operator_name?: string;
  sim_country?: string;
  sim_serial?: string;
}

interface CreateWizardProps {
  isOpen: boolean;
  onClose: () => void;
  onCreated: () => void;
  onRepaired: () => void;
  onSetup: () => void;
}

const STEPS = [
  t("Device Profile", "Cihaz profili"),
  t("System Image", "Sistem imajı"),
];

export default function CreateWizard({
  isOpen,
  onClose,
  onCreated,
  onRepaired,
  onSetup,
}: CreateWizardProps) {
  // ── Step tracking ──
  const [step, setStep] = useState(0);

  // ── Step 0: Name + Fingerprint Profile (merged) ──
  const [name, setName] = useState("");
  const [profiles, setProfiles] = useState<FingerprintProfile[]>([]);
  const [selectedProfile, setSelectedProfile] = useState("");
  const [showNewProfileForm, setShowNewProfileForm] = useState(false);
  // New profile form fields
  const [newProfile, setNewProfile] = useState<FingerprintProfile>({
    name: "",
    brand: "",
    model: "",
    manufacturer: "",
    device: "",
    fingerprint: "",
    dpi: 420,
    resolution_w: 1080,
    resolution_h: 1920,
    imei: "",
    imei2: "",
    meid: "",
    phone_number: "",
    sim_operator: "",
    sim_operator_name: "",
    sim_country: "",
    sim_serial: "",
  });

  // ── Step 1: System Image ──
  const [native, setNative] = useState("");
  const [defaults, configure] = useState({
    default_abi: "",
    default_api_level: 34,
    default_tag: "",
  });
  const [images, setImages] = useState<SystemImage[]>([]);
  const [apiLevel, setApiLevel] = useState<number | null>(null);
  const [abi, setAbi] = useState("");
  const [tag, setTag] = useState("");
  const [hardwareKeyboard, setHardwareKeyboard] = useState(true);

  // ── UI state ──
  const [revision, retry] = useState(0);
  const [repairable, setRepairable] = useState(false);
  const [needsSetup, setNeedsSetup] = useState(false);
  const [loading, setLoading] = useState(false);
  const [creating, setCreating] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState("");
  const [statusMsg, setStatusMsg] = useState("");

  // ── Download progress ──
  const [downloadLines, setDownloadLines] = useState<string[]>([]);
  const [downloadPercent, setDownloadPercent] = useState<number | null>(null);
  const unlistenRef = useRef<UnlistenFn | null>(null);

  // ── Fetch data when wizard opens ──
  useEffect(() => {
    if (!isOpen) return;
    setError("");
    setStatusMsg("");
    setStep(0);
    setShowNewProfileForm(false);
    setSelectedProfile("");
    setImages([]);
    setApiLevel(null);
    setAbi("");
    setTag("");
    setLoading(true);
    setDownloadLines([]);
    setDownloadPercent(null);
    // Clean up any lingering event listener
    if (unlistenRef.current) {
      unlistenRef.current();
      unlistenRef.current = null;
    }

    // Generate random device name
    const adjectives = [
      "Alpha",
      "Beta",
      "Delta",
      "Gamma",
      "Neo",
      "Optima",
      "Prime",
      "Quantum",
      "Swift",
      "Ultra",
    ];
    const nouns = [
      "Device",
      "Emu",
      "Instance",
      "Lab",
      "Node",
      "Runner",
      "Sandbox",
      "Station",
      "Test",
      "VM",
    ];
    const rand = (arr: string[]) => arr[Math.floor(Math.random() * arr.length)];
    setName(`${rand(adjectives)}_${rand(nouns)}`);
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    let active = true;
    setError("");
    setRepairable(false);
    setNeedsSetup(false);
    setLoading(true);
    const sdkInfo = studio("info");
    Promise.all([
      sdkInfo
        .then((info) => {
          if (info.sdk && (!info.emulator || !info.adb)) return [];
          return invoke<SystemImage[]>("list_available_images_cmd");
        })
        .catch((e) => {
          if (active) setError(e?.message ?? String(e));
          return [] as SystemImage[];
        }),
      invoke<FingerprintProfile[]>("list_profiles"),
      invoke<typeof defaults>("get_config"),
      sdkInfo,
    ])
      .then(([imgs, fpProfiles, cfg, info]) => {
        if (!active) return;
        setRepairable(!!info.repairTools);
        setNeedsSetup(!info.sdk || !info.adb || !info.emulator);
        setImages(imgs);
        setProfiles(fpProfiles);
        setNative(info.abi);
        configure(cfg);
        if (imgs.length > 0) {
          const abi =
            info.abi === "arm64-v8a" && cfg.default_abi === "x86_64"
              ? info.abi
              : cfg.default_abi;
          const preferred =
            imgs.find(
              (i) =>
                i.abi === abi &&
                i.tag === cfg.default_tag &&
                i.api_level === cfg.default_api_level,
            ) ||
            imgs.find((i) => i.abi === abi && i.tag === cfg.default_tag) ||
            imgs.find((i) => i.abi === info.abi) ||
            imgs[0];
          setApiLevel(preferred.api_level);
          setAbi(preferred.abi);
          setTag(preferred.tag);
        }
      })
      .catch((e: any) => {
        if (active) setError(e?.message ?? String(e));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [isOpen, revision]);

  const repairTools = async () => {
    setLoading(true);
    try {
      await studio("repair_tools");
      onRepaired();
      retry((n) => n + 1);
    } catch (e) {
      setError(String(e));
      setLoading(false);
    }
  };

  // ── Derived: unique API levels, ABIs, tags ──
  const apiLevels = useMemo(() => {
    const levels = [...new Set(images.map((img) => img.api_level))];
    levels.sort((a, b) => b - a);
    return levels;
  }, [images]);

  const abis = useMemo(() => {
    if (apiLevel === null) return [];
    const list = [
      ...new Set(
        images
          .filter((img) => img.api_level === apiLevel)
          .map((img) => img.abi),
      ),
    ];
    // x86_64 first
    list.sort((a, b) => {
      if (a === "x86_64") return -1;
      if (b === "x86_64") return 1;
      return a.localeCompare(b);
    });
    return list;
  }, [images, apiLevel]);

  const tags = useMemo(() => {
    if (apiLevel === null || !abi) return [];
    const list = [
      ...new Set(
        images
          .filter((img) => img.api_level === apiLevel && img.abi === abi)
          .map((img) => img.tag),
      ),
    ];
    // google_apis first
    list.sort((a, b) => {
      if (a === "google_apis") return -1;
      if (b === "google_apis") return 1;
      return a.localeCompare(b);
    });
    return list;
  }, [images, apiLevel, abi]);

  const currentDescription = useMemo(() => {
    if (apiLevel === null || !abi || !tag) return "";
    const img = images.find(
      (i) => i.api_level === apiLevel && i.abi === abi && i.tag === tag,
    );
    return img?.description ?? "";
  }, [images, apiLevel, abi, tag]);

  // ── Handlers ──
  const handleApiChange = (level: number) => {
    setApiLevel(level);
    const matching = images
      .filter((img) => img.api_level === level)
      .sort((a, b) => {
        const score = (i: SystemImage) =>
          Number(i.abi === native) * 4 +
          Number(i.tag === defaults.default_tag) * 2 +
          Number(i.abi === defaults.default_abi);
        return score(b) - score(a);
      });
    if (matching.length > 0) {
      setAbi(matching[0].abi);
      const tagMatches = matching.filter((img) => img.abi === matching[0].abi);
      setTag(tagMatches.length > 0 ? tagMatches[0].tag : "");
    } else {
      setAbi("");
      setTag("");
    }
  };

  const handleAbiChange = (newAbi: string) => {
    setAbi(newAbi);
    const matching = images.filter(
      (img) => img.api_level === apiLevel && img.abi === newAbi,
    );
    setTag(matching.length > 0 ? matching[0].tag : "");
  };

  const handleNewProfileChange = (
    field: keyof FingerprintProfile,
    value: string | number,
  ) => {
    setNewProfile((prev) => ({ ...prev, [field]: value }));
  };

  const handleSaveNewProfile = async () => {
    if (
      !newProfile.name.trim() ||
      !newProfile.brand.trim() ||
      !newProfile.model.trim()
    ) {
      setError("Profile name, brand, and model are required");
      return;
    }
    setError("");
    try {
      const saved = await invoke<FingerprintProfile>("create_profile", {
        profile: newProfile,
      });
      setProfiles((prev) => [...prev, saved]);
      setSelectedProfile(saved.name);
      setShowNewProfileForm(false);
      // Reset form
      setNewProfile({
        name: "",
        brand: "",
        model: "",
        manufacturer: "",
        device: "",
        fingerprint: "",
        dpi: 420,
        resolution_w: 1080,
        resolution_h: 1920,
        imei: "",
        imei2: "",
        meid: "",
        phone_number: "",
        sim_operator: "",
        sim_operator_name: "",
        sim_country: "",
        sim_serial: "",
      });
    } catch (e: any) {
      setError(e?.message ?? String(e));
    }
  };

  const handleDeleteProfile = async (profileName: string) => {
    try {
      if (!(await confirm("Delete " + profileName + "?"))) return;
      await invoke("delete_profile", { name: profileName });
      setProfiles((prev) => prev.filter((p) => p.name !== profileName));
      if (selectedProfile === profileName) {
        setSelectedProfile("");
      }
    } catch (e: any) {
      setError(e?.message ?? String(e));
    }
  };

  // ── Final create ──
  const installed = images.some(
    (i) =>
      i.api_level === apiLevel && i.abi === abi && i.tag === tag && i.installed,
  );
  const handleCreate = async () => {
    if (!name.trim()) {
      setError("Device name is required");
      return;
    }
    if (apiLevel === null || !abi || !tag) {
      setError("Please select a complete system image (API, ABI, and variant)");
      return;
    }
    setError("");
    setStatusMsg("");
    setDownloadLines([]);
    setDownloadPercent(null);

    if (required && required !== apiLevel) {
      setError("Profile requires API " + required);
      return;
    }
    if (
      abi !== native &&
      !(await confirm("Host ABI is " + native + ". Continue with " + abi + "?"))
    )
      return;
    const pkg = `system-images;android-${apiLevel};${tag};${abi}`;

    if (!installed) {
      if (
        !(await confirm(
          t(
            "Install this Android SDK package and accept the Android SDK license terms?",
            "Bu Android SDK paketi kurulsun ve Android SDK lisans koşulları kabul edilsin mi?",
          ) +
            "\n" +
            pkg,
        ))
      )
        return;
      setInstalling(true);
      try {
        // Set up progress listener before starting install
        const unlisten = await listen<{ package: string; line: string }>(
          "download-progress",
          (event) => {
            if (event.payload.package !== pkg) return;
            setDownloadLines((prev) => {
              const next = [...prev.slice(-100), event.payload.line];
              // Try to detect a percentage from the line
              const pctMatch = event.payload.line.match(/(\d+)%/);
              if (pctMatch) {
                setDownloadPercent(parseInt(pctMatch[1], 10));
              }
              return next;
            });
          },
        );
        unlistenRef.current = unlisten;

        // Install system image
        setInstalling(true);
        setStatusMsg(`Downloading system image: ${pkg}...`);
        await invoke("install_system_image_cmd", { package: pkg });
      } catch (e) {
        setError(String(e));
        return;
      } finally {
        unlistenRef.current?.();
        unlistenRef.current = null;
        setInstalling(false);
        setStatusMsg("");
      }
    }
    // Create AVD with fingerprint profile (resolution/DPI set from profile)
    setCreating(true);
    setStatusMsg("Creating device...");
    try {
      await invoke("create_device", {
        name: name.trim(),
        apiLevel,
        abi,
        tag,
        fingerprintProfile: selectedProfile || null,
        hardwareKeyboard,
      });
      setName("");
      setSelectedProfile("");
      setStatusMsg("");
      onCreated();
      onClose();
    } catch (e: any) {
      setError(e?.message ?? String(e));
      setStatusMsg("");
    } finally {
      setCreating(false);
    }
  };

  const overlayClick = (e: React.MouseEvent) => {
    if (
      !busy &&
      (e.target as HTMLElement).classList.contains("modal-overlay")
    ) {
      onClose();
    }
  };

  const nextStep = () => setStep((s) => Math.min(s + 1, STEPS.length - 1));
  const prevStep = () => setStep((s) => Math.max(s - 1, 0));

  // ── Selected profile details for display ──
  const selectedProfileObj = profiles.find((p) => p.name === selectedProfile);

  const release =
    selectedProfileObj?.fingerprint.split(":")[1]?.split("/")[0] || "";
  const required = (
    {
      "10": 29,
      "11": 30,
      "12": 31,
      "12L": 32,
      "13": 33,
      "14": 34,
      "15": 35,
      "16": 36,
    } as Record<string, number>
  )[release];
  useEffect(() => {
    if (required && images.length) handleApiChange(required);
  }, [required, images]);
  if (!isOpen) return null;

  const busy = loading || creating || installing;

  return (
    <div className="modal-overlay" onClick={overlayClick}>
      <div className="modal" style={{ width: "520px" }}>
        <h2>{t("New Device", "Yeni cihaz")}</h2>

        {/* ── Step Indicators ── */}
        <div className="wizard-steps">
          {STEPS.map((label, i) => (
            <div
              key={label}
              className={`wizard-step ${i === step ? "active" : ""} ${i < step ? "done" : ""}`}
              onClick={() => {
                if (i < step) setStep(i);
              }}
            >
              <span className="wizard-step-num">{i < step ? "✓" : i + 1}</span>
              <span className="wizard-step-label">{label}</span>
            </div>
          ))}
        </div>

        {loading && (
          <p className="status-msg">
            <span className="status-spinner" /> {t("Loading...", "Yükleniyor…")}
          </p>
        )}

        {/* ═══════════════ STEP 0: Device Name + Fingerprint Profile ═══════════════ */}
        {step === 0 && (
          <div className="wizard-step-body">
            <label>{t("Device Name", "Cihaz adı")}</label>
            <input
              type="text"
              placeholder="My Device"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoFocus
              disabled={busy}
            />

            <label>
              {t(
                "Device Profile (sets resolution & DPI)",
                "Cihaz profili (çözünürlük ve DPI)",
              )}
            </label>

            {/* Existing profiles list */}
            {profiles.length > 0 ? (
              <div className="profile-list">
                {profiles.map((p) => (
                  <div
                    key={p.name}
                    className={`profile-card ${selectedProfile === p.name ? "profile-card-selected" : ""}`}
                    onClick={() => {
                      setSelectedProfile(p.name);
                      setShowNewProfileForm(false);
                    }}
                  >
                    <div className="profile-card-main">
                      <span className="profile-card-name">{p.name}</span>
                      <span className="profile-card-meta">
                        {p.brand} — {p.model} — {p.resolution_w}×
                        {p.resolution_h} @ {p.dpi}dpi
                      </span>
                    </div>
                    <div className="profile-card-actions">
                      {selectedProfile === p.name && (
                        <span className="profile-check">✓</span>
                      )}
                      <button
                        className="btn-ghost profile-delete-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleDeleteProfile(p.name);
                        }}
                        title="Delete profile"
                      >
                        ✕
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            ) : (
              <div className="image-desc">
                No device profiles yet. Create one below.
              </div>
            )}

            {/* Selected profile details */}
            {required && !apiLevels.includes(required) && (
              <p>API {required} unavailable</p>
            )}
            {selectedProfileObj && (
              <div className="image-desc profile-details">
                <strong>{selectedProfileObj.name}</strong>
                <div className="profile-details-grid">
                  <span>Brand: {selectedProfileObj.brand}</span>
                  <span>Model: {selectedProfileObj.model}</span>
                  <span>Manufacturer: {selectedProfileObj.manufacturer}</span>
                  <span>Device: {selectedProfileObj.device}</span>
                  <span>DPI: {selectedProfileObj.dpi}</span>
                  <span>
                    Resolution: {selectedProfileObj.resolution_w}×
                    {selectedProfileObj.resolution_h}
                  </span>
                </div>
                <div className="profile-fp">
                  Fingerprint: {selectedProfileObj.fingerprint}
                </div>
              </div>
            )}

            {/* Toggle New Profile Form */}
            {!showNewProfileForm ? (
              <button
                className="btn-secondary"
                style={{ marginTop: "8px", width: "100%" }}
                onClick={() => setShowNewProfileForm(true)}
                disabled={busy}
              >
                + Create New Profile
              </button>
            ) : (
              <div className="new-profile-form">
                <h4
                  style={{
                    marginBottom: "12px",
                    fontSize: "0.85rem",
                    fontWeight: 600,
                    color: "var(--text-secondary)",
                  }}
                >
                  New Device Profile
                </h4>
                <label>{t("Profile Name", "Profil adı")}</label>
                <input
                  type="text"
                  placeholder="e.g. Galaxy S24"
                  value={newProfile.name}
                  onChange={(e) =>
                    handleNewProfileChange("name", e.target.value)
                  }
                />
                <div className="profile-form-row">
                  <div>
                    <label>{t("Brand", "Marka")}</label>
                    <input
                      type="text"
                      placeholder="samsung"
                      value={newProfile.brand}
                      onChange={(e) =>
                        handleNewProfileChange("brand", e.target.value)
                      }
                    />
                  </div>
                  <div>
                    <label>Model</label>
                    <input
                      type="text"
                      placeholder="SM-S928B"
                      value={newProfile.model}
                      onChange={(e) =>
                        handleNewProfileChange("model", e.target.value)
                      }
                    />
                  </div>
                </div>
                <div className="profile-form-row">
                  <div>
                    <label>{t("Manufacturer", "Üretici")}</label>
                    <input
                      type="text"
                      placeholder="samsung"
                      value={newProfile.manufacturer}
                      onChange={(e) =>
                        handleNewProfileChange("manufacturer", e.target.value)
                      }
                    />
                  </div>
                  <div>
                    <label>{t("Device Code", "Cihaz kodu")}</label>
                    <input
                      type="text"
                      placeholder="e3q"
                      value={newProfile.device}
                      onChange={(e) =>
                        handleNewProfileChange("device", e.target.value)
                      }
                    />
                  </div>
                </div>
                <label>Fingerprint</label>
                <input
                  type="text"
                  placeholder="samsung/e3qxxx/e3q:14/UP1A..."
                  value={newProfile.fingerprint}
                  onChange={(e) =>
                    handleNewProfileChange("fingerprint", e.target.value)
                  }
                />
                <div className="profile-form-row">
                  <div>
                    <label>DPI</label>
                    <input
                      type="number"
                      value={newProfile.dpi}
                      onChange={(e) =>
                        handleNewProfileChange(
                          "dpi",
                          parseInt(e.target.value) || 0,
                        )
                      }
                    />
                  </div>
                  <div>
                    <label>{t("Resolution (W×H)", "Çözünürlük (G×Y)")}</label>
                    <div style={{ display: "flex", gap: "6px" }}>
                      <input
                        type="number"
                        placeholder="1080"
                        value={newProfile.resolution_w}
                        onChange={(e) =>
                          handleNewProfileChange(
                            "resolution_w",
                            parseInt(e.target.value) || 0,
                          )
                        }
                        style={{ flex: 1 }}
                      />
                      <span
                        style={{
                          color: "var(--text-muted)",
                          alignSelf: "center",
                        }}
                      >
                        ×
                      </span>
                      <input
                        type="number"
                        placeholder="1920"
                        value={newProfile.resolution_h}
                        onChange={(e) =>
                          handleNewProfileChange(
                            "resolution_h",
                            parseInt(e.target.value) || 0,
                          )
                        }
                        style={{ flex: 1 }}
                      />
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", gap: "8px", marginTop: "12px" }}>
                  <button
                    className="btn-primary"
                    onClick={handleSaveNewProfile}
                    disabled={busy}
                  >
                    {t("Save Profile", "Profili kaydet")}
                  </button>
                  <button
                    className="btn-secondary"
                    onClick={() => setShowNewProfileForm(false)}
                  >
                    {t("Cancel", "İptal")}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}

        {/* ═══════════════ STEP 1: System Image ═══════════════ */}
        {step === 1 && (
          <div className="wizard-step-body">
            <label>{t("API Level", "API seviyesi")}</label>
            <select
              value={apiLevel ?? ""}
              onChange={(e) => handleApiChange(Number(e.target.value))}
              disabled={busy || !!required || apiLevels.length === 0}
            >
              {apiLevels.length === 0 && (
                <option value="">-- None available --</option>
              )}
              {apiLevels.map((lvl) => (
                <option key={lvl} value={lvl}>
                  API {lvl}
                </option>
              ))}
            </select>

            <label>{t("ABI (Architecture)", "ABI (Mimari)")}</label>
            <select
              value={abi}
              onChange={(e) => handleAbiChange(e.target.value)}
              disabled={busy || abis.length === 0}
            >
              {abis.length === 0 && (
                <option value="">-- Select API first --</option>
              )}
              {abis.map((a) => (
                <option key={a} value={a}>
                  {a}
                </option>
              ))}
            </select>

            <label>{t("Variant (Tag)", "Varyant (Etiket)")}</label>
            <select
              value={tag}
              onChange={(e) => setTag(e.target.value)}
              disabled={busy || tags.length === 0}
            >
              {tags.length === 0 && (
                <option value="">-- Select ABI first --</option>
              )}
              {tags.map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>

            <small>
              {installed
                ? t("Installed", "Kurulu")
                : t("Download required", "İndirme gerekli")}
            </small>
            {currentDescription && (
              <div className="image-desc">{currentDescription}</div>
            )}
          </div>
        )}

        {/* ── Messages ── */}
        {statusMsg && (
          <p className="status-msg">
            <span className="status-spinner" /> {statusMsg}
          </p>
        )}
        {error && <p className="error-msg">{error}</p>}
        {repairable ? (
          <button className="btn-primary" disabled={busy} onClick={repairTools}>
            {t("Repair SDK layout", "SDK klasörlerini düzelt")}
          </button>
        ) : (
          needsSetup && (
            <button className="btn-secondary" disabled={busy} onClick={onSetup}>
              {t(
                "Finish Android SDK setup in Workspace",
                "Android SDK kurulumunu Çalışma alanında tamamla",
              )}
            </button>
          )
        )}

        {/* ── Download Progress Bar ── */}
        {installing && (
          <div className="download-progress">
            {downloadPercent !== null ? (
              <div className="progress-bar-container">
                <div
                  className="progress-bar-fill"
                  style={{ width: `${downloadPercent}%` }}
                />
                <span className="progress-bar-label">{downloadPercent}%</span>
              </div>
            ) : (
              <div className="progress-bar-container">
                <div className="progress-bar-indeterminate" />
                <span className="progress-bar-label">Downloading...</span>
              </div>
            )}
            {downloadLines.length > 0 && (
              <div className="download-lines">
                {downloadLines.slice(-8).map((line, i) => (
                  <div key={i} className="download-line">
                    {line}
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {/* ── Hardware Keyboard toggle ── */}
        {step === STEPS.length - 1 && (
          <label
            style={{
              display: "flex",
              alignItems: "center",
              gap: "8px",
              marginTop: "12px",
              cursor: "pointer",
            }}
          >
            <input
              type="checkbox"
              checked={hardwareKeyboard}
              onChange={(e) => setHardwareKeyboard(e.target.checked)}
            />
            <span>
              {t(
                "Enable hardware keyboard (use PC keyboard in the emulator)",
                "Bilgisayar klavyesini kullan",
              )}
            </span>
          </label>
        )}

        {/* ── Navigation Buttons ── */}
        <div className="modal-actions">
          <button
            className="btn-secondary"
            onClick={() => (installing ? studio("cancel") : onClose())}
            disabled={creating}
          >
            {t("Cancel", "İptal")}
          </button>
          <div style={{ display: "flex", gap: "8px", marginLeft: "auto" }}>
            {step > 0 && (
              <button
                className="btn-secondary"
                onClick={prevStep}
                disabled={busy}
              >
                {t("Back", "Geri")}
              </button>
            )}
            {step < STEPS.length - 1 ? (
              <button
                className="btn-primary"
                onClick={nextStep}
                disabled={busy || repairable || !images.length}
              >
                {t("Next", "İleri")}
              </button>
            ) : (
              <button
                className="btn-primary"
                onClick={handleCreate}
                disabled={busy || !abi || !tag || apiLevel === null}
              >
                {installing
                  ? t("Downloading…", "İndiriliyor…")
                  : creating
                    ? t("Creating…", "Oluşturuluyor…")
                    : t("Create Device", "Cihaz oluştur")}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
