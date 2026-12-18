import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function shortPath(path: string, max = 42) {
  if (path.length <= max) return path;
  const head = path.slice(0, Math.floor((max - 3) / 2));
  const tail = path.slice(-Math.floor((max - 3) / 2));
  return `${head}...${tail}`;
}

/** Compact age for dense lists: 5m, 3h, 2d. */
export function shortTime(timestamp: number) {
  if (!timestamp) return '';
  const value = timestamp < 1_000_000_000_000 ? timestamp * 1000 : timestamp;
  const minutes = Math.floor(Math.max(0, Date.now() - value) / 60_000);
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

export function relativeTime(timestamp: number) {
  if (!timestamp) return '';
  const value = timestamp < 1_000_000_000_000 ? timestamp * 1000 : timestamp;
  const diff = Math.max(0, Date.now() - value);
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 1) return '刚刚';
  if (minutes < 60) return `${minutes} 分钟前`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} 小时前`;
  return `${Math.floor(hours / 24)} 天前`;
}
