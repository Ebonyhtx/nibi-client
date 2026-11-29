/** toolId → builder 注册表（build.mjs 依序执行；每件可独立重跑）。 */
import * as libreoffice from "./libreoffice.mjs";
import * as mathTex from "./math-tex.mjs";
import * as mathVenv from "./math-venv.mjs";
import * as pandoc from "./pandoc.mjs";
import * as poppler from "./poppler.mjs";
import * as python from "./python.mjs";
import * as qpdf from "./qpdf.mjs";

export const TOOL_BUILDERS = [qpdf, pandoc, poppler, libreoffice, python, mathVenv, mathTex];
