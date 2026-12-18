import { describe, expect, it } from 'vitest';
import { clampReviewWidth, reviewPaneBounds } from './reviewPaneLayout';

describe('workspace splitter sizes', () => {
  it('keeps 280px for chat with open sidebar at the Tauri minimum', () => {
    expect(reviewPaneBounds(840 - 272)).toEqual({ min: 260, max: 264 });
    expect(clampReviewWidth(440, reviewPaneBounds(568)!)).toBe(264);
  });
  it('uses the measured space and switches to a stack below both minima', () => {
    expect(reviewPaneBounds(563)).toBeNull();
    expect(reviewPaneBounds(564)).toEqual({ min: 260, max: 260 });
    expect(reviewPaneBounds(840 - 56)).toEqual({ min: 260, max: 480 });
  });
  it('clamps and rounds sizes without producing overflow', () => {
    const bounds = reviewPaneBounds(1000)!;
    expect(clampReviewWidth(180, bounds)).toBe(260);
    expect(clampReviewWidth(450.9, bounds)).toBe(451);
    expect(clampReviewWidth(1200, bounds)).toBe(696);
  });
});
