// SPDX-License-Identifier: AGPL-3.0-only
// The effects of the settings the docs offer, through the website's follow() (lipian-labs-website,
// src/scripts/follow.ts): only Shimmer of the backgrounds that draw, so the 3D ones and the
// Image, which need the website's hero, are never bundled here. Each module is downloaded only
// when chosen.
import { follow } from "lipian-labs-website/src/scripts/follow.ts";

const ambient = () => import("lipian-labs-website/src/scripts/ambient.ts");
const pointer = () => import("lipian-labs-website/src/scripts/pointer.ts");

follow("backdrop", { shimmer: () => import("lipian-labs-website/src/scripts/shimmer.ts") });
// Drift and Sweep are CSS only (the website's ambient.css).
follow("ambient", { blocks: ambient, lines: ambient });
follow("pointer", { spotlight: pointer, tilt: pointer, parallax: pointer, all: pointer });
