// Generates the configuration reference pages from the repo's schema.json
// (option names, types and descriptions, from the Rust doc comments) and
// examples/vindu.yaml (example values and the `default:` comments).
//
// Writes src/content/docs/reference/settings/<area>.md,
// src/content/docs/reference/programs/<program>.mdx,
// src/content/docs/reference/tweaks.mdx, src/content/docs/reference/wsl.mdx and
// src/content/docs/reference/install.mdx. All are gitignored; `npm run dev` and
// `npm run build` run this first.

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { isMap, isPair, isScalar, parseDocument, stringify } from "yaml";

const repo = new URL("../../", import.meta.url);
const out = new URL("../src/content/docs/reference/", import.meta.url);

const schema = JSON.parse(readFileSync(new URL("schema.json", repo), "utf8"));
const defs = schema.$defs;
const exampleSource = readFileSync(new URL("examples/vindu.yaml", repo), "utf8");
const example = parseDocument(exampleSource);

/** Follows a `$ref` to its definition. */
function deref(s) {
  return s?.$ref ? defs[s.$ref.replace("#/$defs/", "")] : s;
}

/** Strips the `null` that every optional field allows. */
function nonNull(s) {
  if (Array.isArray(s.type)) {
    const types = s.type.filter((t) => t !== "null");
    return { ...s, type: types.length === 1 ? types[0] : types };
  }
  for (const key of ["anyOf", "oneOf"]) {
    if (s[key]) {
      const rest = s[key].filter((x) => x.type !== "null");
      if (rest.length === 1) return { description: s.description, ...rest[0] };
    }
  }
  return s;
}

/** The fixed values a schema allows, with their descriptions, or null. */
function choices(s) {
  s = deref(s);
  if (s.enum) return s.enum.map((value) => ({ value }));
  const list = s.oneOf ?? s.anyOf;
  if (list && list.every((x) => "const" in x)) {
    return list.map((x) => ({ value: x.const, description: x.description }));
  }
  return null;
}

const code = (v) => "`" + (typeof v === "string" ? v : JSON.stringify(v)) + "`";

/** A short, human type for a schema, in markdown. */
function typeText(s) {
  if (s === true) return "any JSON value";
  s = nonNull(s);
  if (s.$ref) return typeText(deref(s));
  const fixed = choices(s);
  if (fixed) return fixed.map((c) => code(c.value)).join(", ");
  if ("const" in s) return code(s.const);
  for (const key of ["anyOf", "oneOf"]) {
    if (s[key]) return s[key].map(typeText).join(" or ");
  }
  switch (s.type) {
    case "boolean":
      return "`true` or `false`";
    case "integer":
    case "number":
      return "number";
    case "string":
      return "text";
    case "array":
      return `list of ${typeText(s.items)}`;
    case "object":
      return s.additionalProperties ? `map of name → ${typeText(s.additionalProperties)}` : s.properties ? "options" : "map";
    default:
      return String(s.type);
  }
}

/** Values of nested enums worth listing with their own descriptions. */
function choiceList(s) {
  s = nonNull(s);
  const fixed = choices(s.$ref ? deref(s) : s) ?? (s.anyOf ?? s.oneOf ?? []).flatMap((x) => choices(x) ?? []);
  if (!fixed.some((c) => c.description)) return "";
  return fixed.map((c) => `- ${code(c.value)}${c.description ? `: ${inline(c.description)}` : ""}`).join("\n");
}

/** Doc comment text as MDX: keeps paragraphs, escapes `<`, `{` and `}` outside code. */
function inline(text) {
  return text
    .split("`")
    .map((part, i) => (i % 2 ? part : part.replace(/[<{}]/g, (c) => `&#${c.charCodeAt(0)};`)))
    .join("`")
    .replace(/([^\n])\n(?!\n)/g, "$1 ");
}

/** The example config node at a path, or undefined. */
function exampleNode(path) {
  return example.getIn(path, true);
}

/** The `default: ...` part of the comment after an example value. */
function exampleDefault(node) {
  const match = node?.comment?.match(/default:\s*(.+)$/);
  if (!match) return null;
  const value = match[1].trim();
  return /\s/.test(value) && !/^".*"$/.test(value) ? value : code(value.replace(/^"(.*)"$/, "$1"));
}

/** The example config for a section, comments and all, as YAML source. */
function exampleBlock(path) {
  let parent = example.contents;
  let pair;
  for (const key of path) {
    pair = parent.items.find((p) => isPair(p) && String(p.key) === key);
    if (!pair) return null;
    parent = pair.value;
  }
  const start = exampleSource.lastIndexOf("\n", pair.key.range[0]) + 1;
  const end = pair.value.range[2];
  const lines = exampleSource.slice(start, end).trimEnd().split("\n");
  const indent = lines[0].match(/^ */)[0].length;
  const body = lines.map((l) => l.slice(indent)).join("\n");
  // Wrap it back in its parent keys so it can be pasted as is.
  return path
    .slice(0, -1)
    .reduceRight((inner, key, i) => `${"  ".repeat(i)}${key}:\n${inner}`, body.replace(/^/gm, "  ".repeat(path.length - 1)));
}

/** The definition behind a group of options (a property with options of its
 * own, e.g. `settings.network.proxy`), or null. */
function group(prop) {
  const def = deref(nonNull(prop));
  return def?.properties && !def.additionalProperties ? def : null;
}

/** One `###` section per property of a definition, in the example config's
 * order (which follows the Windows Settings pages), then the rest. `see`
 * replaces the example for properties documented in their own section. A
 * group of options is followed by a section per option in it, named
 * `<group>.<option>`. */
function options(def, examplePath, see = {}, prefix = "") {
  const props = deref(def).properties ?? {};
  const parent = examplePath.length ? exampleNode(examplePath) : undefined;
  const order = isMap(parent) ? parent.items.map((p) => String(p.key)) : [];
  const rank = (name) => (order.includes(name) ? order.indexOf(name) : order.length);
  return Object.entries(props)
    .sort(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b))
    .map(([name, prop]) => {
      const inner = see[name] ? null : group(prop);
      if (inner) {
        const lines = [`### \`${prefix}${name}\``, ""];
        if (prop.description) lines.push(inline(prop.description), "");
        lines.push(`- **Type:** options, listed below as \`${prefix}${name}.<option>\``);
        return [lines.join("\n"), options(inner, [...examplePath, name], {}, `${prefix}${name}.`)].join("\n\n");
      }
      const node = see[name] ? undefined : exampleNode([...examplePath, name]);
      const lines = [`### \`${prefix}${name}\``, ""];
      if (prop.description) lines.push(inline(prop.description), "");
      const list = choiceList(prop);
      lines.push(`- **Type:** ${typeText(prop)}`);
      const def = exampleDefault(node);
      if (def) lines.push(`- **Default:** ${def}`);
      if (node !== undefined) {
        const value = isScalar(node) || isMap(node) ? node.toJSON() : node;
        const text = stringify({ [name]: value }).trimEnd();
        if (!text.includes("\n")) lines.push(`- **Example:** \`${text}\``);
        else lines.push(`- **Example:**`, "", "  ```yaml", text.replace(/^/gm, "  "), "  ```");
      }
      if (see[name]) lines.push(`- See ${see[name]}.`);
      if (list) lines.push("", "Values:", "", list);
      return lines.join("\n");
    })
    .join("\n\n");
}

/** Writes a file only if its content changed, so a running `astro dev`
 * doesn't see every page deleted and re-added. */
function write(url, text) {
  if (existsSync(url) && readFileSync(url, "utf8") === text) return;
  writeFileSync(url, text);
}

function page({ title, description, order, body }) {
  return [
    "---",
    `title: ${JSON.stringify(title)}`,
    `description: ${JSON.stringify(description)}`,
    ...(order !== undefined ? ["sidebar:", `  order: ${order}`] : []),
    "editUrl: false",
    "---",
    "",
    "{/* Generated by docs/scripts/reference.mjs from schema.json and examples/vindu.yaml. Don't edit. */}",
    "",
    body.trim(),
    "",
  ].join("\n");
}

// Settings areas, one page each.
const settingsDir = new URL("settings/", out);
mkdirSync(settingsDir, { recursive: true });
const areas = Object.entries(deref(schema.properties.settings).properties);
// Remove pages for areas that no longer exist.
for (const file of readdirSync(settingsDir)) {
  if (!areas.some(([area]) => file === `${area}.mdx`)) rmSync(new URL(file, settingsDir));
}
for (const [area, prop] of areas) {
  const def = nonNull(prop);
  const title = area[0].toUpperCase() + area.slice(1);
  const block = exampleBlock(["settings", area]);
  const body = [
    `${(prop.description ?? "").split(" ").length > 3 ? inline(prop.description) + " " : ""}These options go under \`settings.${area}\`. Every option is optional: leave out what you don't want vindu to manage.`,
    block ? `\`\`\`yaml\n${block}\n\`\`\`` : "",
    "## Options",
    options(def, ["settings", area]),
  ];
  write(
    new URL(`${area}.mdx`, settingsDir),
    page({ title, description: `settings.${area}: ${prop.description ?? ""}`, body: body.join("\n\n") }),
  );
}

// Programs, one page each.
const programsDir = new URL("programs/", out);
mkdirSync(programsDir, { recursive: true });
const programs = Object.entries(deref(schema.properties.programs).properties);
for (const file of readdirSync(programsDir)) {
  if (!programs.some(([name]) => file === `${name}.mdx`)) rmSync(new URL(file, programsDir));
}
for (const [name, prop] of programs) {
  const def = nonNull(prop);
  const title = name[0].toUpperCase() + name.slice(1);
  const block = exampleBlock(["programs", name]);
  const body = [
    `${inline(prop.description ?? "")} These options go under \`programs.${name}\`. \`enable\` is required; every other option is optional.`,
    block ? `\`\`\`yaml\n${block}\n\`\`\`` : "",
    "## Options",
    options(def, ["programs", name]),
  ];
  write(
    new URL(`${name}.mdx`, programsDir),
    page({ title, description: `programs.${name}: ${prop.description ?? ""}`, body: body.join("\n\n") }),
  );
}

// Tweaks.
const tweaksBody = [
  `${inline(schema.properties.tweaks.description)} Every tweak is optional: leave out what you don't want Vindu to manage.`,
  "Tweaks made of policies go back to the Windows default by deleting the policy, not by writing the opposite value. Several only take effect after Windows restarts; `vindu apply` says so when one changed.",
  `\`\`\`yaml\n${exampleBlock(["tweaks"])}\n\`\`\``,
  "## Options",
  options(defs.Tweaks, ["tweaks"]),
];
write(
  new URL("tweaks.mdx", out),
  page({ title: "Tweaks", description: "The tweaks section: policies, boot and hardware behavior, classic menus.", body: tweaksBody.join("\n\n") }),
);

// WSL.
const wsl = deref(nonNull(schema.properties.wsl));
const distroExample = exampleNode(["wsl", "distros"])?.items?.find((p) => isMap(p.value));
const distroName = distroExample ? String(distroExample.key) : "Ubuntu-24.04";
const wslBody = [
  inline(schema.properties.wsl.description),
  "Having a `wsl` section at all installs WSL itself, which needs admin rights and may ask for a restart. Run `vindu apply` again after restarting. See [Setting Up WSL](/Vindu/guides/wsl/) for a walkthrough.",
  `\`\`\`yaml\n${exampleBlock(["wsl"])}\n\`\`\``,
  "## `wsl`",
  options(wsl, ["wsl"], { distros: "[Distro options](#distro-options)", config: "[`.wslconfig` options](#wslconfig-options)" }),
  "## Distro options",
  `Each entry under \`wsl.distros\` is \`true\` to only install the distro, or a map of these options. Inside the distro, vindu sets things up in this order: user, \`/etc/wsl.conf\`, apt packages, Docker, git settings, repos, scripts.`,
  options(defs.DistroOptions, ["wsl", "distros", distroName]),
  "## Script options",
  `A script is a path, or a map with these keys: \`{ path: wsl/root.sh, user: root }\`. vindu keeps a copy of each script that ran in \`/var/lib/vindu/scripts\` inside the distro and runs it again whenever the file differs.`,
  options(defs.ScriptOptions, []),
  "## `.wslconfig` options",
  `${inline(wsl.properties.config.description)} Restart WSL with \`vindu apply --restart-wsl\` or \`wsl --shutdown\`.`,
  options(defs.WslConfig, ["wsl", "config"]),
];
write(
  new URL("wsl.mdx", out),
  page({ title: "WSL", description: "The wsl section: distros, wsl.conf, apt packages, Docker, git, repos, scripts and .wslconfig.", body: wslBody.join("\n\n") }),
);

// Install.
const install = deref(nonNull(schema.properties.install));
const installBody = [
  inline(schema.properties.install.description),
  "See [Installing Windows](/Vindu/guides/install-media/) for how to make the media and what happens when it boots.",
  `\`\`\`yaml\n${exampleBlock(["install"])}\n\`\`\``,
  "## `install`",
  options(install, ["install"], { user: "[User options](#user-options)" }),
  "## User options",
  options(defs.User, ["install", "user"]),
];
write(
  new URL("install.mdx", out),
  page({ title: "Install", description: "The install section: how vindu media installs Windows.", body: installBody.join("\n\n") }),
);

console.log(`reference: ${areas.length} settings pages, ${programs.length} program pages, tweaks.mdx, wsl.mdx and install.mdx`);
