// Type-only check: a caller may send a translated All files row marked allFiles
// without the English label (D-004-1). Fails to compile if the generated
// declaration drops `allFiles` (TS2353).
import type { NativeFilePick } from "./generated/native.file.pick";

type Filters = NativeFilePick["request"]["filters"];

export const translatedWildcardRow: Filters = [
  { name: "Arquivos FITS", extensions: ["fits"] },
  { name: "Todos os arquivos", extensions: ["*"], allFiles: true },
];
