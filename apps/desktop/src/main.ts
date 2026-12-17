/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { mount } from "svelte";
import App from "@/app/App.svelte";
import "@/styles.css";

const target = document.getElementById("root");
if (!target) throw new Error("missing #root element");

mount(App, { target });
