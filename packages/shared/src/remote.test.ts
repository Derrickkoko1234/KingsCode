import { describe, expect, it } from "vite-plus/test";

import { isPlainHttpPairingHost } from "./hostClassification.ts";
import {
  buildPairingAppLink,
  readPairingAppLink,
  RemoteBackendUrlMissingError,
  RemotePairingTokenMissingError,
  RemotePairingUrlInvalidError,
  resolveRemotePairingTarget,
  setPairingTokenOnUrl,
} from "./remote.ts";

describe("remote", () => {
  it("derives backend urls and token from a pairing url", () => {
    expect(
      resolveRemotePairingTarget({
        pairingUrl: "https://remote.example.com/pair#token=pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://remote.example.com/",
      wsBaseUrl: "wss://remote.example.com/",
      routes: ["https://remote.example.com"],
    });
  });

  it("accepts pairing urls that still use a query token", () => {
    expect(
      resolveRemotePairingTarget({
        pairingUrl: "https://remote.example.com/pair?token=pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://remote.example.com/",
      wsBaseUrl: "wss://remote.example.com/",
      routes: ["https://remote.example.com"],
    });
  });

  it("only reads alternate routes when the token is in the fragment", () => {
    expect(
      resolveRemotePairingTarget({
        pairingUrl:
          "https://primary.example.com/pair?token=old#route=https%3A%2F%2Fbackup.example.com",
      }).routes,
    ).toEqual(["https://primary.example.com"]);
  });

  it("derives backend urls from hosted app pairing links", () => {
    expect(
      resolveRemotePairingTarget({
        pairingUrl:
          "https://app.t3.codes/pair?host=https%3A%2F%2Fdesktop.tailnet.ts.net%3A44342%2F#token=pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://desktop.tailnet.ts.net:44342/",
      wsBaseUrl: "wss://desktop.tailnet.ts.net:44342/",
      routes: ["https://desktop.tailnet.ts.net:44342"],
    });
  });

  it("reads the primary origin followed by distinct alternates from the CLI format", () => {
    const pairingUrl =
      "https://box.tailnet.ts.net/pair#token=CODE%2B123&route=http%3A%2F%2F192.168.1.10%3A3773&route=https%3A%2F%2Fcode.example.com";
    expect(resolveRemotePairingTarget({ pairingUrl })).toEqual({
      credential: "CODE+123",
      httpBaseUrl: "https://box.tailnet.ts.net/",
      wsBaseUrl: "wss://box.tailnet.ts.net/",
      routes: [
        "https://box.tailnet.ts.net",
        "http://192.168.1.10:3773",
        "https://code.example.com",
      ],
    });
  });

  it("filters unsafe origins and keeps the token in the outer fragment", () => {
    const credential = "pairing-token";
    const url = new URL("https://primary.example.com/pair?token=old&route=https://ignored.example");
    const candidates = [
      "https://PRIMARY.example.com:443/",
      "https://backup.example.com",
      "https://backup.example.com:443/",
      "http://100.127.255.255:3773",
      "http://printer.local.:3773",
      "http://[fe80::1]:3773",
      "http://public.example.com",
      "http://100.128.0.1",
      "http://box.ts.net",
      "//missing-scheme.example.com",
      "wss://wrong-scheme.example.com",
      "https://@empty-userinfo.example.com",
      `https://user:${credential}@userinfo.example.com`,
      `https://query.example.com/?token=${credential}`,
      "https://empty-query.example.com?",
      `https://fragment.example.com/#token=${credential}`,
      "https://empty-fragment.example.com#",
      `https://path.example.com/${credential}`,
    ];
    const fragment = new URLSearchParams([["token", credential]]);
    for (const candidate of candidates) fragment.append("route", candidate);
    url.hash = fragment.toString();

    const parsed = resolveRemotePairingTarget({ pairingUrl: url.href });
    expect(parsed.credential).toBe(credential);
    expect(parsed.routes).toEqual([
      "https://primary.example.com",
      "https://backup.example.com",
      "http://100.127.255.255:3773",
      "http://printer.local.:3773",
      "http://[fe80::1]:3773",
    ]);

    const built = setPairingTokenOnUrl(url, credential, candidates);
    expect(built.searchParams.has("token")).toBe(false);
    expect(new URLSearchParams(built.hash.slice(1)).getAll("route")).toEqual(
      parsed.routes.slice(1),
    );
    expect(built.hash.match(/pairing-token/g)).toHaveLength(1);
  });

  it("caps the list at eight alternates in order in both builders and parsers", () => {
    const candidates = Array.from(
      { length: 10 },
      (_, index) => `https://route${index}.example.com`,
    );
    const url = new URL("https://primary.example.com/pair");
    const built = setPairingTokenOnUrl(url, "abc", candidates);
    expect(new URLSearchParams(built.hash.slice(1)).getAll("route")).toEqual(
      candidates.slice(0, 8),
    );

    const fragment = new URLSearchParams([["token", "abc"]]);
    for (const candidate of candidates) fragment.append("route", candidate);
    url.hash = fragment.toString();
    expect(resolveRemotePairingTarget({ pairingUrl: url.href }).routes).toEqual([
      url.origin,
      ...candidates.slice(0, 8),
    ]);
  });

  it("keeps legacy public HTTP pairing fields without returning an unsafe route", () => {
    expect(
      resolveRemotePairingTarget({ pairingUrl: "http://public.example.com/pair?token=old" }),
    ).toEqual({
      credential: "old",
      httpBaseUrl: "http://public.example.com/",
      wsBaseUrl: "ws://public.example.com/",
      routes: [],
    });
  });

  it("allows plain HTTP only to loopback, private, link-local, CGNAT, and .local hosts", () => {
    const allowed = [
      "localhost.",
      "127.255.0.1",
      "[::1]",
      "[::ffff:7f00:1]",
      "10.0.0.1",
      "172.31.0.1",
      "192.168.0.1",
      "169.254.0.1",
      "100.64.0.1",
      "100.127.255.255",
      "[fd00::1]",
      "[febf::1]",
      "machine.local",
    ];
    const rejected = [
      "0.0.0.0",
      "[::]",
      "100.63.255.255",
      "100.128.0.1",
      "172.32.0.1",
      "198.18.0.1",
      "[fec0::1]",
      "[::ffff:808:808]",
      "8.8.8.8",
      "box.tailnet.ts.net",
      "machine",
    ];
    expect(allowed.filter((host) => !isPlainHttpPairingHost(host))).toEqual([]);
    expect(rejected.filter(isPlainHttpPairingHost)).toEqual([]);
  });

  it("derives backend urls from a host and pairing code", () => {
    expect(
      resolveRemotePairingTarget({
        host: "https://remote.example.com",
        pairingCode: "pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://remote.example.com/",
      wsBaseUrl: "wss://remote.example.com/",
      routes: ["https://remote.example.com"],
    });
  });

  it("treats a protocol-relative host as https", () => {
    expect(
      resolveRemotePairingTarget({
        host: "//remote.example.com",
        pairingCode: "pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://remote.example.com/",
      wsBaseUrl: "wss://remote.example.com/",
      routes: ["https://remote.example.com"],
    });
  });

  it("collapses extra leading slashes instead of producing an empty host", () => {
    expect(
      resolveRemotePairingTarget({
        host: "///example.com",
        pairingCode: "pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://example.com/",
      wsBaseUrl: "wss://example.com/",
      routes: ["https://example.com"],
    });
  });

  it("does not double-prepend https when the host already carries a scheme", () => {
    expect(
      resolveRemotePairingTarget({
        host: "//https://example.com",
        pairingCode: "pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://example.com/",
      wsBaseUrl: "wss://example.com/",
      routes: ["https://example.com"],
    });
  });

  it("preserves host ports when normalizing a bare host input", () => {
    expect(
      resolveRemotePairingTarget({
        host: "myserver.com:3000",
        pairingCode: "pairing-token",
      }),
    ).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://myserver.com:3000/",
      wsBaseUrl: "wss://myserver.com:3000/",
      routes: ["https://myserver.com:3000"],
    });
  });

  it("rejects unsupported direct pairing URL protocols", () => {
    let pairingUrlError: unknown;
    try {
      resolveRemotePairingTarget({
        pairingUrl: "ftp://remote.example.com/pair#token=pairing-token",
      });
    } catch (cause) {
      pairingUrlError = cause;
    }

    expect(pairingUrlError).toBeInstanceOf(RemotePairingUrlInvalidError);
    expect(pairingUrlError).toMatchObject({ protocol: "ftp:" });
    expect((pairingUrlError as RemotePairingUrlInvalidError).cause).toBeUndefined();
  });

  it("uses distinct structural errors for missing pairing inputs", () => {
    expect(() => resolveRemotePairingTarget({})).toThrowError(RemoteBackendUrlMissingError);
    expect(() =>
      resolveRemotePairingTarget({ pairingUrl: "https://remote.example.com/pair" }),
    ).toThrowError(RemotePairingTokenMissingError);
    expect(() =>
      resolveRemotePairingTarget({
        host: "https://user:secret@remote.example.com/path?token=sensitive#fragment",
      }),
    ).toThrowError(
      expect.objectContaining({
        _tag: "RemotePairingCodeMissingError",
        host: "remote.example.com",
      }),
    );
  });

  it("round-trips pairing urls through app links on every channel scheme", () => {
    const pairingUrl = "https://vps.example.com/pair#token=ABC123";
    const appLink = buildPairingAppLink(pairingUrl);
    expect(appLink.startsWith("kingscode://pair?")).toBe(true);
    expect(readPairingAppLink(appLink)).toBe(pairingUrl);
    expect(readPairingAppLink(appLink.replace("kingscode:", "kingscode-dev:"))).toBe(pairingUrl);
    expect(readPairingAppLink(appLink.replace("kingscode:", "t3code-dev:"))).toBe(pairingUrl);
    expect(readPairingAppLink("kingscode://pair")).toBeNull();
    expect(readPairingAppLink(appLink.replace("//pair?", "//pair/other?"))).toBeNull();
    expect(
      readPairingAppLink(`kingscode://threads?pairingUrl=${encodeURIComponent(pairingUrl)}`),
    ).toBeNull();
    expect(
      readPairingAppLink(`https://pair?pairingUrl=${encodeURIComponent(pairingUrl)}`),
    ).toBeNull();
  });
});
