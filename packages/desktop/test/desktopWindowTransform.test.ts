import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  WINDOW_TRANSFORM_SETTLE_MS,
  attachLinuxWindowTransformState,
  createWindowTransformTracker,
  isWindowTransforming,
} from "../src/main/desktopWindowTransform.js";

afterEach(() => {
  vi.useRealTimers();
});

describe("createWindowTransformTracker", () => {
  it("turns on at the first bump and settles after the quiet window", () => {
    vi.useFakeTimers();
    const changes: boolean[] = [];
    const tracker = createWindowTransformTracker((value) => changes.push(value));

    tracker.bump();
    expect(tracker.active).toBe(true);
    expect(changes).toEqual([true]);

    // 连续事件只续定时，不重复通知开启。
    vi.advanceTimersByTime(WINDOW_TRANSFORM_SETTLE_MS - 1);
    tracker.bump();
    vi.advanceTimersByTime(WINDOW_TRANSFORM_SETTLE_MS - 1);
    expect(tracker.active).toBe(true);
    expect(changes).toEqual([true]);

    vi.advanceTimersByTime(1);
    expect(tracker.active).toBe(false);
    expect(changes).toEqual([true, false]);
  });

  it("does not notify after dispose", () => {
    vi.useFakeTimers();
    const changes: boolean[] = [];
    const tracker = createWindowTransformTracker((value) => changes.push(value));
    tracker.bump();
    tracker.dispose();
    vi.advanceTimersByTime(WINDOW_TRANSFORM_SETTLE_MS * 2);
    tracker.bump();
    expect(changes).toEqual([true]);
  });
});

describe("attachLinuxWindowTransformState", () => {
  it("tracks resize and move on Linux only", () => {
    vi.useFakeTimers();
    const win = new EventEmitter() as EventEmitter & { once: EventEmitter["once"] };
    const changes: boolean[] = [];
    attachLinuxWindowTransformState(win as never, (value) => changes.push(value), "linux");

    expect(isWindowTransforming(win as never)).toBe(false);
    win.emit("resize");
    expect(isWindowTransforming(win as never)).toBe(true);
    vi.advanceTimersByTime(WINDOW_TRANSFORM_SETTLE_MS);
    expect(isWindowTransforming(win as never)).toBe(false);

    win.emit("move");
    expect(isWindowTransforming(win as never)).toBe(true);
    expect(changes).toEqual([true, false, true]);
  });

  it("does nothing on non-Linux platforms", () => {
    const win = new EventEmitter();
    const changes: boolean[] = [];
    attachLinuxWindowTransformState(win as never, (value) => changes.push(value), "win32");
    win.emit("resize");
    expect(isWindowTransforming(win as never)).toBe(false);
    expect(changes).toEqual([]);
  });
});
