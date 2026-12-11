import { createHash } from 'node:crypto';
import { lstatSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parse } from 'yaml';

export interface PortSpec {
  base: number;
  stride?: number;
}

export interface VerifyCommand {
  name: string;
  when?: string[];
  run: string;
  timeoutSec?: number;
}

export interface VelaConfig {
  version: number;
  worktree: {
    sharedDirectories: string[];
    copyFiles: string[];
  };
  isolation: {
    ports: Record<string, PortSpec>;
    env: Record<string, string>;
  };
  verify: {
    fast: VerifyCommand[];
    full: VerifyCommand[];
  };
}

export interface LoadedConfig {
  config: VelaConfig;
  hash: string;
  paths: string[];
}

export interface ConfigFile {
  /** Repository-relative config path, hashed as a domain separator. */
  path: string;
  /** Exact bytes read from disk, before YAML parsing or normalization. */
  content: Buffer;
}

const DEFAULT_CONFIG: VelaConfig = {
  version: 1,
  worktree: {
    sharedDirectories: [],
    copyFiles: [],
  },
  isolation: {
    ports: {},
    env: {},
  },
  verify: {
    fast: [],
    full: [],
  },
};

const FORBIDDEN_SHARED_PATH = /(^|[\\/])(target|build|dist|out|bin|obj)([\\/]|$)/i;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function mergeObjects(
  base: Record<string, unknown>,
  overlay: Record<string, unknown>,
): Record<string, unknown> {
  const result: Record<string, unknown> = { ...base };
  for (const [key, value] of Object.entries(overlay)) {
    const current = result[key];
    result[key] =
      isRecord(current) && isRecord(value)
        ? mergeObjects(current, value)
        : value;
  }
  return result;
}

function stringArray(value: unknown, field: string): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.some((item) => typeof item !== 'string')) {
    throw new Error(`${field} must be an array of strings`);
  }
  return value;
}

function verifyCommands(value: unknown, field: string): VerifyCommand[] {
  if (value === undefined) return [];
  if (!Array.isArray(value)) {
    throw new Error(`${field} must be an array`);
  }
  return value.map((item, index) => {
    if (!isRecord(item)) {
      throw new Error(`${field}[${index}] must be an object`);
    }
    if (typeof item.name !== 'string' || !item.name.trim()) {
      throw new Error(`${field}[${index}].name is required`);
    }
    if (typeof item.run !== 'string' || !item.run.trim()) {
      throw new Error(`${field}[${index}].run is required`);
    }
    return {
      name: item.name,
      run: item.run,
      when: stringArray(item.when, `${field}[${index}].when`),
      timeoutSec:
        typeof item.timeoutSec === 'number' ? item.timeoutSec : undefined,
    };
  });
}

function normalizeConfig(raw: unknown): VelaConfig {
  if (!isRecord(raw)) {
    throw new Error('Vela config root must be an object');
  }
  const worktree = isRecord(raw.worktree) ? raw.worktree : {};
  const isolation = isRecord(raw.isolation) ? raw.isolation : {};
  const verify = isRecord(raw.verify) ? raw.verify : {};
  const portsRaw = isRecord(isolation.ports) ? isolation.ports : {};
  const ports: Record<string, PortSpec> = {};
  for (const [name, value] of Object.entries(portsRaw)) {
    if (!isRecord(value) || typeof value.base !== 'number') {
      throw new Error(`isolation.ports.${name}.base must be a number`);
    }
    ports[name] = {
      base: value.base,
      stride: typeof value.stride === 'number' ? value.stride : undefined,
    };
  }
  const envRaw = isRecord(isolation.env) ? isolation.env : {};
  const env: Record<string, string> = {};
  for (const [name, value] of Object.entries(envRaw)) {
    if (typeof value !== 'string') {
      throw new Error(`isolation.env.${name} must be a string`);
    }
    env[name] = value;
  }
  return {
    version: typeof raw.version === 'number' ? raw.version : 1,
    worktree: {
      sharedDirectories: stringArray(
        worktree.sharedDirectories,
        'worktree.sharedDirectories',
      ),
      copyFiles: stringArray(worktree.copyFiles, 'worktree.copyFiles'),
    },
    isolation: { ports, env },
    verify: {
      fast: verifyCommands(verify.fast, 'verify.fast'),
      full: verifyCommands(verify.full, 'verify.full'),
    },
  };
}

export function validateConfig(config: VelaConfig): void {
  for (const item of config.worktree.sharedDirectories) {
    if (!item.trim()) {
      throw new Error('worktree.sharedDirectories cannot contain empty paths');
    }
    if (FORBIDDEN_SHARED_PATH.test(item.replaceAll('\\', '/'))) {
      throw new Error(
        `Refusing to share build output directory: ${item}. Use copyFiles or regenerate it inside the worktree.`,
      );
    }
  }
  for (const [name, spec] of Object.entries(config.isolation.ports)) {
    if (!Number.isInteger(spec.base) || spec.base < 1 || spec.base > 65535) {
      throw new Error(`isolation.ports.${name}.base must be a valid TCP port`);
    }
  }
}

interface ReadConfigFile {
  fullPath: string;
  file: ConfigFile;
}

function readConfigFile(root: string, name: string): ReadConfigFile | null {
  const fullPath = resolve(root, name);
  const stat = lstatSync(fullPath, { throwIfNoEntry: false });
  if (!stat) return null;
  if (!stat.isFile()) throw new Error(`${name} must be a regular repository file`);
  return { fullPath, file: { path: name, content: readFileSync(fullPath) } };
}

function readYaml(file: ConfigFile, fullPath: string): Record<string, unknown> {
  const parsed = parse(file.content.toString('utf8'));
  if (parsed === null || parsed === undefined) return {};
  if (!isRecord(parsed)) {
    throw new Error(`${fullPath} must contain a YAML object`);
  }
  return parsed;
}

/**
 * Hashes the exact bytes of each config file, including unknown keys such as
 * lifecycle commands that the parser does not model yet. The path and file
 * order are length-prefixed into the digest so identical bytes cannot collide
 * across `.vela.yaml` / `.vela.local.yaml`, and moving content between the two
 * files changes the hash.
 */
export function configHash(files: readonly ConfigFile[]): string {
  const hash = createHash('sha256');
  for (const file of files) {
    const name = Buffer.from(file.path, 'utf8');
    hash.update(`${name.length}:`).update(name);
    hash.update(`${file.content.length}:`).update(file.content);
  }
  return hash.digest('hex');
}

export function loadConfig(rootPath: string): LoadedConfig {
  const root = resolve(rootPath);
  const main = readConfigFile(root, '.vela.yaml');
  const local = readConfigFile(root, '.vela.local.yaml');
  const files = [main, local].filter(
    (entry): entry is ReadConfigFile => entry !== null,
  );
  const merged = mergeObjects(
    main ? readYaml(main.file, main.fullPath) : {},
    local ? readYaml(local.file, local.fullPath) : {},
  );
  const config = normalizeConfig({
    ...DEFAULT_CONFIG,
    ...merged,
    worktree: {
      ...DEFAULT_CONFIG.worktree,
      ...(isRecord(merged.worktree) ? merged.worktree : {}),
    },
    isolation: {
      ...DEFAULT_CONFIG.isolation,
      ...(isRecord(merged.isolation) ? merged.isolation : {}),
    },
    verify: {
      ...DEFAULT_CONFIG.verify,
      ...(isRecord(merged.verify) ? merged.verify : {}),
    },
  });
  validateConfig(config);
  return {
    config,
    hash: configHash(files.map((entry) => entry.file)),
    paths: files.map((entry) => entry.fullPath),
  };
}
