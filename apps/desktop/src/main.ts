/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { mount } from "svelte";
import App from "@/app/App.svelte";
/* JetBrains Mono ships with the application (Fontsource,
 * OFL-1.1), so the editor surface renders identically on
 * machines without the font installed. Regular and bold are
 * the only weights the interface uses; unicode-range subsets
 * keep the Vietnamese glyphs available without loading every
 * subset up front. */
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/700.css";
import "@/styles.css";

const target = document.getElementById("root");
if (!target) throw new Error("missing #root element");

mount(App, { target });
