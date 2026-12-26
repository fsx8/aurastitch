import { normalizeKeyCombo, type KeyCombo } from "./keys";

export type CommandLike = {
  id: string;
  defaultShortcuts?: KeyCombo[];
};

export type KeymapOverridesV1 = {
  version: 1;
  overrides: Record<KeyCombo, string | null>;
};

const KEYMAP_STORAGE_KEY = "aurastitch.keymap";

export function emptyKeymapOverrides(): KeymapOverridesV1 {
  return { version: 1, overrides: {} };
}

export function loadKeymapOverrides(storage: Pick<Storage, "getItem">): KeymapOverridesV1 {
  try {
    const raw = storage.getItem(KEYMAP_STORAGE_KEY);
    if (!raw) return emptyKeymapOverrides();
    const parsed = JSON.parse(raw) as unknown;

    // v1
    if (
      parsed &&
      typeof parsed === "object" &&
      "version" in parsed &&
      parsed.version === 1 &&
      "overrides" in parsed &&
      parsed.overrides &&
      typeof parsed.overrides === "object"
    ) {
      const overrides: Record<KeyCombo, string | null> = {};
      for (const [k, v] of Object.entries(parsed.overrides)) {
        const nk = normalizeKeyCombo(k);
        if (!nk) continue;
        if (v === null) overrides[nk] = null;
        else if (typeof v === "string") overrides[nk] = v;
      }
      return { version: 1, overrides };
    }

    // Legacy: plain object mapping combo -> commandId/null
    if (parsed && typeof parsed === "object") {
      const overrides: Record<KeyCombo, string | null> = {};
      for (const [k, v] of Object.entries(parsed)) {
        const nk = normalizeKeyCombo(k);
        if (!nk) continue;
        if (v === null) overrides[nk] = null;
        else if (typeof v === "string") overrides[nk] = v;
      }
      return { version: 1, overrides };
    }
  } catch {
    // ignore
  }
  return emptyKeymapOverrides();
}

export function saveKeymapOverrides(storage: Pick<Storage, "setItem">, keymap: KeymapOverridesV1) {
  storage.setItem(KEYMAP_STORAGE_KEY, JSON.stringify(keymap));
}

export type DefaultShortcutConflict = {
  combo: KeyCombo;
  commandIds: string[];
  winner: string;
};

export type EffectiveKeymap = {
  keyToCommand: Record<KeyCombo, string>;
  commandToKeys: Record<string, KeyCombo[]>;
  defaultConflicts: DefaultShortcutConflict[];
};

export function computeEffectiveKeymap(
  commands: CommandLike[],
  keymap: KeymapOverridesV1,
): EffectiveKeymap {
  const exists = new Set(commands.map((c) => c.id));

  const defaultKeyToCommand: Record<KeyCombo, string> = {};
  const keyToCommand: Record<KeyCombo, string> = {};
  const conflictsByCombo: Record<KeyCombo, string[]> = {};

  for (const c of commands) {
    for (const rawCombo of c.defaultShortcuts ?? []) {
      const combo = normalizeKeyCombo(rawCombo);
      if (!combo) continue;
      const prev = defaultKeyToCommand[combo];
      if (!prev) {
        defaultKeyToCommand[combo] = c.id;
        continue;
      }
      if (prev !== c.id) {
        const list = conflictsByCombo[combo] ?? [prev];
        if (!list.includes(c.id)) list.push(c.id);
        conflictsByCombo[combo] = list;
        // First-registered wins; keep existing mapping.
      }
    }
  }

  // Start from defaults, then apply user overrides.
  Object.assign(keyToCommand, defaultKeyToCommand);

  // Apply user overrides (authoritative per key).
  for (const [rawCombo, v] of Object.entries(keymap.overrides)) {
    const combo = normalizeKeyCombo(rawCombo);
    if (!combo) continue;
    if (v === null) {
      delete keyToCommand[combo];
      continue;
    }
    if (typeof v === "string" && exists.has(v)) {
      keyToCommand[combo] = v;
    }
  }

  const commandToKeys: Record<string, KeyCombo[]> = {};
  for (const [combo, commandId] of Object.entries(keyToCommand)) {
    (commandToKeys[commandId] ??= []).push(combo);
  }
  for (const keys of Object.values(commandToKeys)) {
    keys.sort();
  }

  const defaultConflicts: DefaultShortcutConflict[] = Object.entries(conflictsByCombo)
    .map(([combo, commandIds]) => ({
      combo,
      commandIds: commandIds.slice().sort(),
      winner: defaultKeyToCommand[combo] ?? commandIds[0] ?? "",
    }))
    .sort((a, b) => a.combo.localeCompare(b.combo));

  return { keyToCommand, commandToKeys, defaultConflicts };
}
