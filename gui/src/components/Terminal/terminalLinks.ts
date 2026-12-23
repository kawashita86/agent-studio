import type { ILinkHandler } from '@xterm/xterm'
import { isOpenableUrl } from '../../bridge/nativeApi'

/** Activation of any terminal link, plain URL or OSC 8: only web and mail targets are opened, everything else is inert. */
export function openTerminalLink(event: MouseEvent, uri: string): void {
  event.preventDefault()
  if (!isOpenableUrl(uri)) return
  window.hydra.openExternal(uri).catch(() => {})
}

/**
 * OSC 8 hyperlinks. Without a handler xterm asks with `confirm()`, which the Tauri window does not allow. Their visible text
 * can differ from the target, so the real target is the `title` of `host` while the pointer is on the link.
 */
export function createOscLinkHandler(host: HTMLElement): ILinkHandler & { dispose: () => void } {
  const hide = () => host.removeAttribute('title')
  return {
    activate: openTerminalLink,
    // The normalized form is what gets opened, and shows look-alike host names as punycode.
    hover: (_event, uri) => {
      host.title = isOpenableUrl(uri) ? new URL(uri).href : uri
    },
    leave: hide,
    // xterm does not call `leave` when it is disposed.
    dispose: hide,
    // Without this xterm drops `mailto:` links. It also lets every other scheme through, hence the check on activation.
    allowNonHttpProtocols: true
  }
}
