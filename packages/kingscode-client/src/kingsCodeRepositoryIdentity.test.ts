import { describe, expect, it } from "vite-plus/test";
import { repositoryGroupingKeyOf } from "@t3tools/contracts";
import {
  decodeProjectIcon,
  mapProjectToShell,
  repositoryIdentityFromGit,
} from "./kingsCodeAdapter.ts";

describe("repositoryIdentityFromGit", () => {
  it("keys SSH and HTTPS remotes of one repository alike", () => {
    const ssh = repositoryIdentityFromGit({
      rootPath: "/a/t3code",
      remoteName: "origin",
      remoteUrl: "git@github.com:PingDotGG/T3Code.git",
    });
    const https = repositoryIdentityFromGit({
      rootPath: "/b/t3code",
      remoteName: "origin",
      remoteUrl: "https://github.com/pingdotgg/t3code",
    });
    expect(ssh?.canonicalKey).toBe("github.com/pingdotgg/t3code");
    expect(ssh && repositoryGroupingKeyOf(ssh)).toBe(https && repositoryGroupingKeyOf(https));
    expect(ssh).toMatchObject({
      provider: "github",
      owner: "pingdotgg",
      name: "t3code",
      rootPath: "/a/t3code",
      webUrl: "https://github.com/pingdotgg/t3code",
      locator: { source: "git-remote", remoteName: "origin" },
    });
  });

  it("has no identity without a hosted remote", () => {
    expect(
      repositoryIdentityFromGit({ rootPath: "/r", remoteName: null, remoteUrl: null }),
    ).toBeNull();
    expect(
      repositoryIdentityFromGit({
        rootPath: "/r",
        remoteName: "origin",
        remoteUrl: "/srv/repo.git",
      }),
    ).toBeNull();
  });
});

describe("mapProjectToShell extras", () => {
  it("maps the favicon, icon override and tracked folders", () => {
    const shell = mapProjectToShell({
      id: "p1",
      name: "App",
      rootPath: "/repo",
      defaultBranch: "main",
      setupScript: null,
      trustClaudeSettings: false,
      createdAtMs: 0,
      updatedAtMs: 0,
      faviconPath: "public/favicon.svg",
      projectIcon: { kind: "emoji", emoji: "🚀" },
      trackedFolders: [{ path: "/other", name: "other" }],
      envVars: {},
    });
    expect(shell.faviconPath).toBe("public/favicon.svg");
    expect(shell.projectIcon).toEqual({ kind: "emoji", emoji: "🚀" });
    expect(shell.trackedFolders).toEqual([{ path: "/other", name: "other" }]);
    expect(decodeProjectIcon({ kind: "unknown-future" })).toBeNull();
  });
});
