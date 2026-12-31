export const DEFAULT_SIDEBAR_WIDTH = 228;
export const MIN_SIDEBAR_WIDTH = 200;
export const MAX_SIDEBAR_WIDTH = 500;
// 窗口减去侧栏后，聊天列窄于这个宽度就算拥挤。
export const MIN_CHAT_COLUMN = 560;

export interface SidebarLayout {
  width: number;
  sections: readonly string[];
}

export function sidebarLayoutKey(organizerKey: string | null): string | null {
  return organizerKey ? `${organizerKey}:layout` : null;
}

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return DEFAULT_SIDEBAR_WIDTH;
  return Math.round(Math.min(Math.max(width, MIN_SIDEBAR_WIDTH), MAX_SIDEBAR_WIDTH));
}

export function readSidebarLayout(
  storage: Pick<Storage, 'getItem'>,
  key: string | null,
): SidebarLayout {
  if (!key) return { width: DEFAULT_SIDEBAR_WIDTH, sections: [] };
  const raw = storage.getItem(key);
  if (raw === null) return { width: DEFAULT_SIDEBAR_WIDTH, sections: [] };
  const parsed: unknown = JSON.parse(raw);
  if (
    typeof parsed !== 'object' || parsed === null ||
    typeof (parsed as { width?: unknown }).width !== 'number' ||
    !Array.isArray((parsed as { sections?: unknown }).sections) ||
    !(parsed as { sections: unknown[] }).sections.every((id) => typeof id === 'string' && id.length > 0)
  ) {
    throw new Error('侧边栏布局数据格式不受支持');
  }
  return {
    width: clampSidebarWidth((parsed as { width: number }).width),
    sections: [...new Set((parsed as { sections: string[] }).sections)],
  };
}

export function writeSidebarLayout(
  storage: Pick<Storage, 'setItem'>,
  key: string,
  layout: SidebarLayout,
): void {
  storage.setItem(key, JSON.stringify(layout));
}

export function toggleSidebarSection(sections: readonly string[], sectionKey: string): string[] {
  return sections.includes(sectionKey)
    ? sections.filter((item) => item !== sectionKey)
    : [...sections, sectionKey];
}

/**
 * 借鉴 Alma 的 sbNarrowCollapse：只在「是否拥挤」翻转时动作，
 * 用户在窄窗口手动展开或关闭的选择都保持，不被自动逻辑覆盖。
 */
export function nextNarrowCollapse(input: {
  windowWidth: number;
  sidebarWidth: number;
  collapsed: boolean;
  autoHidden: boolean;
  wasCramped: boolean;
}): { collapsed: boolean; autoHidden: boolean; cramped: boolean } {
  const cramped = input.windowWidth > 0 && input.windowWidth - input.sidebarWidth < MIN_CHAT_COLUMN;
  if (cramped === input.wasCramped) {
    return { collapsed: input.collapsed, autoHidden: input.autoHidden, cramped };
  }
  if (cramped && !input.collapsed) {
    return { collapsed: true, autoHidden: true, cramped };
  }
  if (!cramped && input.autoHidden) {
    return { collapsed: false, autoHidden: false, cramped };
  }
  return { collapsed: input.collapsed, autoHidden: input.autoHidden, cramped };
}
