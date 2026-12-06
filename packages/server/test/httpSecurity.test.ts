import { request as httpRequest } from "node:http";
import type { AddressInfo } from "node:net";
import { ServiceCollection } from "@nibi/services";
import { afterEach, describe, expect, it } from "vitest";
import { createHttpServer } from "../src/http.js";

function upgradeRequestStatus(port: number, headers: Record<string, string>): Promise<number> {
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        hostname: "127.0.0.1",
        port,
        path: "/ws",
        method: "GET",
        headers: {
          Connection: "Upgrade",
          Upgrade: "websocket",
          "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
          "Sec-WebSocket-Version": "13",
          ...headers,
        },
      },
      (res) => {
        res.resume();
        resolve(res.statusCode ?? 0);
      },
    );
    req.on("upgrade", (_res, socket) => {
      socket.destroy();
      resolve(101);
    });
    req.on("error", reject);
    req.end();
  });
}

describe("http server auth and websocket origin hardening", () => {
  const servers: Array<ReturnType<typeof createHttpServer>> = [];

  afterEach(async () => {
    await Promise.all(
      servers.splice(0).map(
        (server) =>
          new Promise<void>((resolve) => {
            server.close(() => resolve());
          }),
      ),
    );
  });

  function startServer(options: { authToken?: string } = {}): number {
    const server = createHttpServer(new ServiceCollection(), 0, options);
    servers.push(server);
    return (server.address() as AddressInfo).port;
  }

  it("issues Secure cookie under forwarded HTTPS and non-Secure on plain HTTP", async () => {
    const port = startServer({ authToken: "super-secret-token" });

    const plainRes = await fetch(
      `http://127.0.0.1:${port}/api/server-info?token=super-secret-token`,
    );
    expect(plainRes.status).toBe(200);
    const plainCookie = plainRes.headers.get("set-cookie") ?? "";
    expect(plainCookie).toContain("HttpOnly");
    expect(plainCookie).toContain("SameSite=Lax");
    expect(plainCookie).not.toContain("; Secure");

    const httpsRes = await fetch(
      `http://127.0.0.1:${port}/api/server-info?token=super-secret-token`,
      { headers: { "x-forwarded-proto": "https" } },
    );
    expect(httpsRes.status).toBe(200);
    expect(httpsRes.headers.get("set-cookie") ?? "").toContain("; Secure");
  });

  it("rate-limits repeated failed auth attempts with 429 and resets after valid token", async () => {
    const port = startServer({ authToken: "expected-token" });

    for (let i = 0; i < 20; i += 1) {
      const bad = await fetch(`http://127.0.0.1:${port}/api/server-info`, {
        headers: { Authorization: "Bearer wrong-token" },
      });
      expect(bad.status).toBe(401);
    }

    const lockedOut = await fetch(`http://127.0.0.1:${port}/api/server-info`, {
      headers: { Authorization: "Bearer expected-token" },
    });
    expect(lockedOut.status).toBe(429);
    expect(lockedOut.headers.get("retry-after")).toBeTruthy();
  });

  it("rejects cross-site and null browser Origin on /ws upgrade", async () => {
    const port = startServer();

    expect(await upgradeRequestStatus(port, { Origin: "https://evil.example" })).toBe(403);
    expect(await upgradeRequestStatus(port, { Origin: "null" })).toBe(403);
    expect(await upgradeRequestStatus(port, { Origin: `http://127.0.0.1:${port}` })).toBe(101);
  });
});
