import { describe, expect, it } from 'vitest';
import {
  clampSidebarWidth,
  DEFAULT_SIDEBAR_WIDTH,
  nextNarrowCollapse,
  readSidebarLayout,
  sidebarLayoutKey,
  toggleSidebarSection,
  writeSidebarLayout,
} from './sidebarLayout';

describe('侧边栏布局', () => {
  it('按环境隔离布局，宽度限幅、分区折叠可读写', () => {
    const windows = sidebarLayoutKey('vela:organizer:v1:["","C:\\\\Users\\\\a"]')!;
    const wsl = sidebarLayoutKey('vela:organizer:v1:["Ubuntu","C:\\\\Users\\\\a"]')!;
    expect(windows).not.toBe(wsl);
    expect(sidebarLayoutKey(null)).toBeNull();

    const saved = new Map<string, string>();
    const storage = {
      getItem: (key: string) => saved.get(key) ?? null,
      setItem: (key: string, value: string) => { saved.set(key, value); },
    };
    expect(readSidebarLayout(storage, windows)).toEqual({ width: DEFAULT_SIDEBAR_WIDTH, sections: [] });
    const sections = toggleSidebarSection([], 'vela:Alpha');
    writeSidebarLayout(storage, windows, { width: 300, sections });
    expect(readSidebarLayout(storage, windows)).toEqual({ width: 300, sections: ['vela:Alpha'] });
    expect(readSidebarLayout(storage, wsl)).toEqual({ width: DEFAULT_SIDEBAR_WIDTH, sections: [] });
    expect(toggleSidebarSection(sections, 'vela:Alpha')).toEqual([]);
  });

  it('损坏旧值和存储不可用不伪装成默认布局', () => {
    expect(() => readSidebarLayout({ getItem: () => '{"width":"300"}' }, 'x')).toThrow();
    expect(() => readSidebarLayout({ getItem: () => { throw new Error('denied'); } }, 'x')).toThrow('denied');
    expect(clampSidebarWidth(100)).toBe(200);
    expect(clampSidebarWidth(999)).toBe(500);
    expect(clampSidebarWidth(Number.NaN)).toBe(DEFAULT_SIDEBAR_WIDTH);
  });

  it('窄窗口只在拥挤状态翻转时收起，尊重手动开关', () => {
    const base = { sidebarWidth: 228, collapsed: false, autoHidden: false, wasCramped: false };
    // 变窄：自动收起
    expect(nextNarrowCollapse({ ...base, windowWidth: 700 }))
      .toEqual({ collapsed: true, autoHidden: true, cramped: true });
    // 一直窄：干预保持原样
    expect(nextNarrowCollapse({ ...base, windowWidth: 650, collapsed: true, autoHidden: true, wasCramped: true }))
      .toEqual({ collapsed: true, autoHidden: true, cramped: true });
    // 变宽：自动恢复
    expect(nextNarrowCollapse({ ...base, windowWidth: 1000, collapsed: true, autoHidden: true, wasCramped: true }))
      .toEqual({ collapsed: false, autoHidden: false, cramped: false });
    // 窄窗口手动展开：autoHidden 清除，之后再变窄不抢走
    expect(nextNarrowCollapse({ ...base, windowWidth: 650, collapsed: false, autoHidden: false, wasCramped: true }))
      .toEqual({ collapsed: false, autoHidden: false, cramped: true });
    // 宽窗口手动关闭：之后变窄再变宽也不会擅自展开
    expect(nextNarrowCollapse({ ...base, windowWidth: 1000, collapsed: true, autoHidden: false, wasCramped: false }))
      .toEqual({ collapsed: true, autoHidden: false, cramped: false });
  });
});
