import { describe, expect, it } from 'vitest';
import { clampTooltipPosition } from './tooltip';

describe('clampTooltipPosition', () => {
  const viewport = { width: 1280, height: 820 };
  const bubble = { width: 120, height: 26 };

  it('clamps left-edge trigger inside viewport margin and keeps origin aimed at trigger', () => {
    const pos = clampTooltipPosition(
      { top: 8, left: 10, right: 38, bottom: 36, width: 28, height: 28 },
      bubble,
      viewport,
      'bottom',
    );
    expect(pos.left).toBe(8);
    expect(pos.top).toBe(42);
    expect(pos.placement).toBe('bottom');
    expect(pos.originX).toBe(16); // trigger center 24 - left 8
  });

  it('clamps right-edge trigger inside viewport margin', () => {
    const pos = clampTooltipPosition(
      { top: 8, left: 1240, right: 1268, bottom: 36, width: 28, height: 28 },
      bubble,
      viewport,
      'bottom',
    );
    expect(pos.left).toBe(1280 - 120 - 8);
    expect(pos.placement).toBe('bottom');
    expect(pos.originX).toBe(102); // trigger center 1254 - left 1152
  });

  it('centers normal triggers horizontally', () => {
    const pos = clampTooltipPosition(
      { top: 8, left: 626, right: 654, bottom: 36, width: 28, height: 28 },
      bubble,
      viewport,
      'bottom',
    );
    expect(pos.left).toBe(580);
    expect(pos.originX).toBe(60);
  });

  it('flips vertically when bottom tooltip would overflow viewport', () => {
    const pos = clampTooltipPosition(
      { top: 786, left: 100, right: 128, bottom: 814, width: 28, height: 28 },
      bubble,
      viewport,
      'bottom',
    );
    expect(pos.placement).toBe('top');
    expect(pos.top).toBe(786 - 26 - 6);
  });

  it('flips vertically when top tooltip would overflow viewport', () => {
    const pos = clampTooltipPosition(
      { top: 4, left: 100, right: 128, bottom: 32, width: 28, height: 28 },
      bubble,
      viewport,
      'top',
    );
    expect(pos.placement).toBe('bottom');
    expect(pos.top).toBe(38);
  });
});
