// @vitest-environment happy-dom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ScreenCaptureOverlayApp } from './ScreenCaptureOverlayApp';
import type { ScreenCaptureOverlayBridge } from './screen-capture-overlay-bridge';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe('ScreenCaptureOverlayApp', () => {
  let root: Root | undefined;
  let container: HTMLDivElement | undefined;

  afterEach(() => {
    act(() => root?.unmount());
    container?.remove();
  });

  it('cancels the capture when the screenshot cannot be loaded', async () => {
    const bridge: ScreenCaptureOverlayBridge = {
      image: vi.fn(async () => {
        throw new Error('gone');
      }),
      ready: vi.fn(async () => undefined),
      finish: vi.fn(async () => undefined),
      pin: vi.fn(async () => undefined),
      cancel: vi.fn(async () => undefined),
    };
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ScreenCaptureOverlayApp bridge={bridge} />);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(bridge.cancel).toHaveBeenCalledOnce();
    expect(bridge.ready).not.toHaveBeenCalled();
    consoleError.mockRestore();
  });

  it('ignores a late image after unmount without creating a URL or cancelling', async () => {
    let resolveImage!: (bytes: Uint8Array) => void;
    const pending = new Promise<Uint8Array>((resolve) => {
      resolveImage = resolve;
    });
    const bridge: ScreenCaptureOverlayBridge = {
      image: vi.fn(() => pending),
      ready: vi.fn(async () => undefined),
      finish: vi.fn(async () => undefined),
      pin: vi.fn(async () => undefined),
      cancel: vi.fn(async () => undefined),
    };
    const createObjectURL = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:late');
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ScreenCaptureOverlayApp bridge={bridge} />);
    });
    await act(async () => {
      root?.unmount();
      root = undefined;
    });
    await act(async () => {
      resolveImage(new Uint8Array([0x89, 0x50, 0x4e, 0x47]));
      await pending;
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(createObjectURL).not.toHaveBeenCalled();
    expect(bridge.cancel).not.toHaveBeenCalled();
    createObjectURL.mockRestore();
  });

  it('does not cancel after a late image rejection following unmount', async () => {
    let rejectImage!: (reason?: unknown) => void;
    const pending = new Promise<Uint8Array>((_resolve, reject) => {
      rejectImage = reject;
    });
    const bridge: ScreenCaptureOverlayBridge = {
      image: vi.fn(() => pending),
      ready: vi.fn(async () => undefined),
      finish: vi.fn(async () => undefined),
      pin: vi.fn(async () => undefined),
      cancel: vi.fn(async () => undefined),
    };
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ScreenCaptureOverlayApp bridge={bridge} />);
    });
    await act(async () => {
      root?.unmount();
      root = undefined;
    });
    await act(async () => {
      rejectImage(new Error('gone'));
      await pending.catch(() => undefined);
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(bridge.cancel).not.toHaveBeenCalled();
    expect(consoleError).not.toHaveBeenCalled();
    consoleError.mockRestore();
  });
});
