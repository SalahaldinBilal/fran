import { HopPosition, HostKeyInfo, SecretSlot } from "./connection";

export type GitProblem = "other" | "notInstalled" | "tooOld" | "notARepository" | "untrustedFolder" | "locked" | "authFailed" | "rejected" | "tooLarge" | "cancelled";

export type ErrorDetail =
  | { kind: "general" }
  | { kind: "notFound" }
  | { kind: "vault" }
  | { kind: "appLocked" }
  | { kind: "osAuthCancelled" }
  | { kind: "lockPasswordRequired" }
  // Linux: polkit doesn't know Fran yet. canInstall says whether pkexec can register it.
  | { kind: "osAuthSetup", canInstall: boolean }
  | { kind: "ssh" }
  | { kind: "syncSignedOut" }
  | { kind: "syncCodeRequired" }
  | { kind: "vpnStopped" }
  // A forge account's token is missing here or no longer accepted.
  | { kind: "forgeSignedOut", account: string }
  | { kind: "git", problem: GitProblem }
  | { kind: "database", code: number | null, sqlState: string | null }
  | { kind: "secretsRequired", slots: SecretSlot[] }
  | { kind: "unknownHostKey", key: HostKeyInfo, hop: HopPosition | null, opensshTrusted: boolean }
  | {
    kind: "hostKeyChanged",
    key: HostKeyInfo,
    knownFingerprint: string,
    knownAlgorithm: string,
    knownAdded: number | null,
    hop: HopPosition | null,
  };

export type AppError = {
  message: string,
  detail: ErrorDetail,
  // The failed connect used a secret whose value lives in a cloud.
  linkedSecret?: boolean,
};
