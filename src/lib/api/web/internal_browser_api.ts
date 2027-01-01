import type { IInternalBrowserApi } from "../shared/internal_browser_api";

export class WebBrowserApi implements IInternalBrowserApi {
  async openInternalBrowser(url: string): Promise<void> {
    // The url can be any model site's page, so it gets no `window.opener`
    // handle back to the app.
    window.open(url, "_blank", "noopener,noreferrer");
  }
}
