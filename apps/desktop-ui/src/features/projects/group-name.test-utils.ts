// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import type { GroupNameKeys } from "@/api/ipc"

/**
 * A stand-in for the Library's `project_group_name_keys` in a mocked host. The
 * rule itself is tested in Rust (`layout::group_name_keys`); this keeps what
 * the tests here need: NFC and lowercase for the name, and for the folder
 * ASCII letters, digits and "(", ")", "." with whitespace, "-", "_" and ":"
 * folded to one "-" and the rest dropped.
 */
export function groupNameKeysDouble(names: readonly string[]): (GroupNameKeys | null)[] {
  return names.map((name) => {
    if (name.trim() === "") return null
    let token = ""
    for (const c of name.normalize("NFKD")) {
      const mapped = /^[A-Za-z0-9().]$/.test(c) ? c : /^[\s\-_:]$/u.test(c) ? "-" : ""
      if (mapped && !(mapped === "-" && token.endsWith("-"))) token += mapped
    }
    token = token.replace(/^[-.]+|[-.]+$/g, "")
    return token === "" ? null : { nameKey: name.normalize("NFC").toLowerCase(), folderKey: token.normalize("NFC").toLowerCase() }
  })
}
