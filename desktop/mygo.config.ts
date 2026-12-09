import { defineConfig } from "mygo-cli";

export default defineConfig({
  name: "记忆中枢",
  identifier: "com.orderye.memoryhub",
  version: "0.1.0",
  // `mygo dev` runs devCommand and loads devUrl; `mygo build` runs
  // buildCommand and embeds frontendDist into the app.
  devUrl: "http://localhost:5173",
  devCommand: "bun run dev:web",
  buildCommand: "bun run build:web",
  frontendDist: "dist",
  bindings: "src/mygo.ts",
  out: "build",
  // Updates are signed with the private key kept outside the repository.
  // Release builds read MYGO_UPDATER_PRIVATE_KEY or the configured key path.
  updates: {
    publicKey: "Z2BykHnfuhDAOVwXWHhe3tz2gJutnKf3jr4CvRPMUIA=",
    github: "orderye/memory-hub",
    privateKey: "~/Library/Application Support/Memory Hub/update-keys/mygo-update.key",
    deltas: 3,
  },
  // Phones: `mygo dev -platform ios` and `-platform android` run the app on a
  // simulator, an emulator or a device (`mygo devices` lists them, and
  // `mygo doctor` tells what is missing). What devices and stores need:
  // ios: { team: "ABCDE12345", infoPlist: { NSCameraUsageDescription: "Scan receipts." } },
  // android: { keystore: "upload.jks", keyAlias: "upload", permissions: ["CAMERA"] },
});
