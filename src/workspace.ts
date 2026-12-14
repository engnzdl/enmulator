import { invoke } from "@tauri-apps/api/core";
export const studio = <T = any>(op: string, id = "", v: unknown = null) =>
  invoke<T>("studio", { op, id, v });
export const task = <T = any>(op: string, id = "", v: unknown = null) =>
  invoke<T>("operation", { op, id, v });
export const tr = localStorage.lang === "tr";
export const t = (en: string, turkish: string) => (tr ? turkish : en);
export const gb = (n: number) => (n / 1073741824).toFixed(2) + " GB";
export const message = (value: unknown) =>
  window.dispatchEvent(new CustomEvent("feedback", { detail: String(value) }));
export type Preferences = {
  name?: string;
  group?: string;
  tags?: string;
  favorite?: boolean;
  automatic?: boolean;
};
export function unique(name: string, names: string[]) {
  let n = 1;
  let value = name + " (clone)";
  while (names.includes(value)) value = name + " (clone " + ++n + ")";
  return value;
}
