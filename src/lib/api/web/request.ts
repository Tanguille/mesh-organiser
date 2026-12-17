import { HttpMethod, IServerRequestApi } from "../shared/server_request_api";
import { isCommandError } from "#lib/utils";
import qs from "qs";

interface Fetch {
  (input: RequestInfo | URL, init?: RequestInit): Promise<Response>;
}

export class ServerRequestApi implements IServerRequestApi {
  public baseUrl: string;
  private fetch: Fetch;

  constructor(baseUrl: string, fetchImpl: Fetch) {
    this.baseUrl = baseUrl;
    // `this.fetch(...)` would call the browser's native fetch with this class as `this`, which
    // throws "Illegal invocation"; the arrow calls it unbound.
    this.fetch = (input, init) => fetchImpl(input, init);
  }

  private async throwIfNotOk(
    response: Response,
    endpoint: string,
  ): Promise<void> {
    if (!response.ok) {
      let obj = null;
      try {
        obj = await response.json();
        console.log(obj);
      } catch {
        // Intentionally ignore JSON parse errors
      }

      if (isCommandError(obj)) {
        // Same fields as a Tauri command rejection, so one error check serves
        // both platforms, while it stays an Error with a readable message.
        throw Object.assign(
          new Error(`${obj.error_message}: ${obj.error_inner_message}`),
          obj,
        );
      } else if (obj) {
        throw new Error(JSON.stringify(obj));
      } else {
        throw new Error(
          `Request to ${endpoint} failed with status ${response.status}: ${response.statusText}`,
        );
      }
    }
  }

  async request<T>(
    endpoint: string,
    method: HttpMethod,
    data: unknown = null,
    version = "1",
  ): Promise<T> {
    let url = this.baseUrl + "/api/v" + version + endpoint;

    const options: RequestInit = {
      method: method,
      credentials: "same-origin",
    };

    if (data != null) {
      if (method === HttpMethod.GET) {
        const obj =
          typeof data === "object" && data !== null && !Array.isArray(data)
            ? (data as Record<string, unknown>)
            : {};
        const filteredData: Record<string, unknown> = Object.fromEntries(
          Object.entries(obj).filter(([_, v]) => v != null),
        );
        url += "?" + qs.stringify(filteredData, { arrayFormat: "repeat" });
      } else {
        options.headers = new Headers({ "content-type": "application/json" });
        options.body = JSON.stringify(data);
      }
    }

    const response = await this.fetch(url, options);

    await this.throwIfNotOk(response, endpoint);

    if (response.body == null || response.status === 204) {
      return {} as T;
    }

    return (await response.json()) as T;
  }

  async requestBinary(
    endpoint: string,
    method: HttpMethod,
    data?: unknown,
    version = "1",
  ): Promise<Uint8Array> {
    const url = this.baseUrl + "/api/v" + version + endpoint;

    const options: RequestInit = {
      method: method,
      credentials: "same-origin",
    };

    if (data != null) {
      options.headers = new Headers({ "content-type": "application/json" });
      options.body = JSON.stringify(data);
    }

    const response = await this.fetch(url, options);

    await this.throwIfNotOk(response, endpoint);

    const arrayBuffer = await response.arrayBuffer();
    return new Uint8Array(arrayBuffer);
  }

  async sendBinary<T>(
    endpoint: string,
    method: HttpMethod,
    data: File,
    version = "1",
    extra_data?: Record<string, string>,
  ): Promise<T> {
    const url = this.baseUrl + "/api/v" + version + endpoint;

    const formData = new FormData();
    formData.append(data.name, data);
    if (extra_data) {
      for (const key in extra_data) {
        formData.append(key, extra_data[key]);
      }
    }

    const response = await this.fetch(url, {
      method: method,
      body: formData,
      credentials: "same-origin",
    });

    await this.throwIfNotOk(response, endpoint);

    if (response.body == null || response.status === 204) {
      return {} as T;
    }

    return (await response.json()) as T;
  }
}
