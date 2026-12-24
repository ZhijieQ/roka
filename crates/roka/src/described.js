const el = (tag, attributes = {}, ...inside) => {
  const it = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) name.startsWith('on') ? it.addEventListener(name.slice(2), value) : value !== undefined && it.setAttribute(name, value);
  it.append(...inside.flat().filter((x) => x !== undefined && x !== null));
  return it;
};
const last = (ref) => ref.split('/').at(-1);
let all, schemas, operations;

/** A schema as TypeScript would write it: pieces of text, and links where a type has a name. */
function type(schema = {}, within = '') {
  if (schema.$ref) return [el('a', { href: `#type ${last(schema.$ref)}` }, last(schema.$ref))];
  if ('const' in schema) return [JSON.stringify(schema.const)];
  if (schema.enum) return [schema.enum.map((x) => JSON.stringify(x)).join(' | ')];
  for (const [name, by] of [['anyOf', ' | '], ['oneOf', ' | '], ['allOf', ' & ']]) {
    if (schema[name]) return schema[name].flatMap((one, n) => [n ? by : '', ...type(one, within)]);
  }
  if (Array.isArray(schema.type)) return [schema.type.join(' | ')];
  if (schema.type === 'array') return schema.prefixItems ? ['[', ...schema.prefixItems.flatMap((one, n) => [n ? ', ' : '', ...type(one, within)]), ']'] : ['Array<', ...type(schema.items, within), '>'];
  if (schema.type === 'object') {
    if (!schema.properties || !Object.keys(schema.properties).length) return ['Record<string, ', ...(typeof schema.additionalProperties === 'object' ? type(schema.additionalProperties, within) : ['unknown']), '>'];
    const further = `${within}  `;
    return ['{\n', ...Object.entries(schema.properties).flatMap(([name, one]) => [
      further, name, schema.required?.includes(name) ? ': ' : '?: ', ...type(one, further), ...limits(one), '\n',
    ]), within, '}'];
  }
  return [schema.type ?? 'unknown'];
}
/** What holds of it beside its type, and what is said of it. */
function limits(one) {
  const inner = one.anyOf?.[0] ?? one;
  const held = ['format', 'pattern', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum', 'minLength', 'maxLength', 'minItems', 'maxItems', 'default', 'x-of'].filter((k) => inner[k] !== undefined && !(k === 'format' && inner[k].startsWith('int')));
  const said = [one.description, held.map((k) => `${k === 'x-of' ? 'id of' : k} ${inner[k]}`).join(', ')].filter(Boolean).join(' — ');
  return said ? [el('span', { class: 'soft' }, `   // ${said}`)] : [];
}

function list() {
  const words = find.value.toLowerCase().split(/\s+/).filter(Boolean);
  const now = decodeURIComponent(location.hash.slice(1));
  const by = Map.groupBy(operations.filter((o) => words.every((w) => o.text.includes(w))), (o) => o.tag);
  document.getElementById('all').replaceChildren(...[...by].flatMap(([tag, some]) => [
    el('h3', {}, tag),
    ...some.map((o) => el('a', { href: `#${o.at}`, title: o.at, 'aria-current': o.at === now ? 'true' : undefined }, el('span', { class: `m ${o.method}` }, o.method), el('span', { class: o.deprecated ? 'old' : '' }, o.path))),
  ]));
}

function show() {
  const now = decodeURIComponent(location.hash.slice(1));
  const main = document.getElementById('one');
  main.scrollTop = 0;
  if (now.startsWith('type ')) {
    const name = now.slice(5);
    const used = operations.filter((o) => o.uses.has(name));
    return main.replaceChildren(el('h2', {}, name), el('p', {}, schemas[name]?.description ?? ''), el('pre', {}, type(schemas[name])), el('h3', {}, 'Where'), ...used.map((o) => el('div', {}, el('a', { href: `#${o.at}` }, o.at))));
  }
  const o = operations.find((one) => one.at === now) ?? operations[0];
  if (!o) return;
  const parts = [el('h2', {}, el('span', { class: `m ${o.method}` }, o.method), ` ${o.path}`), el('p', { class: 'soft' }, [o.operationId, o.security ? 'signed in' : 'anybody'].join(' · '))];
  if (o.description) parts.push(el('p', {}, o.description));
  if (o.parameters?.length) parts.push(el('h3', {}, 'Asked with'), el('dl', {}, o.parameters.flatMap((p) => [el('dt', {}, `${p.name}${p.required ? '' : '?'}`), el('dd', {}, el('code', {}, type(p.schema)), ` ${p.in}`, limits({ ...p.schema, description: p.description }))])));
  for (const [kind, content] of Object.entries(o.requestBody?.content ?? {})) parts.push(el('h3', {}, 'Sent', el('span', { class: 'soft' }, ` ${kind}`)), el('pre', {}, type(content.schema)));
  for (const [status, answer] of Object.entries(o.responses)) {
    if (status === 'default') continue;
    parts.push(el('h3', {}, `${status} `, el('span', { class: 'soft' }, answer.description)));
    for (const [kind, content] of Object.entries(answer.content ?? {})) parts.push(el('pre', {}, el('span', { class: 'soft' }, `${kind}\n`), type(content.schema)));
  }
  const own = o.responses.default?.content?.['application/problem+json']?.schema?.allOf?.[1]?.properties.code.anyOf[1];
  if (own) {
    parts.push(el('h3', {}, 'Refused with, beside what any may be'), el('p', { class: 'codes' }, own.enum.map((c) => el('code', {}, c))));
    for (const [code, values] of Object.entries(own['x-values'] ?? {})) parts.push(el('pre', {}, el('span', { class: 'soft' }, `${code} tells\n`), type(values)));
  }
  parts.push(...tryIt(o));
  main.replaceChildren(...parts);
}

/** Asks for real, as whoever is signed in in this browser. */
function tryIt(o) {
  const given = {};
  const fields = (o.parameters ?? []).filter((p) => p.in !== 'header' || p.name === 'If-Match').map((p) => el('label', {}, p.name, (given[p.name] = el('input', {}))));
  const json = o.requestBody?.content['application/json'] ? el('textarea', { rows: 8, 'aria-label': 'What is sent' }, example(o.requestBody.content['application/json'].schema)) : undefined;
  const answer = el('pre', { hidden: '' });
  const send = async () => {
    const headers = json ? { 'Content-Type': 'application/json' } : {};
    if (o.method !== 'GET') headers['Idempotency-Key'] = crypto.randomUUID();
    const asked = new URLSearchParams();
    let path = o.path;
    for (const p of o.parameters ?? []) {
      const value = given[p.name]?.value;
      if (p.in === 'path') path = path.replace(`{${p.name}}`, encodeURIComponent(value));
      else if (value && p.in === 'query') asked.append(p.name, value);
      else if (value && p.name === 'If-Match') headers['If-Match'] = `"${value.replaceAll('"', '')}"`;
    }
    answer.hidden = false;
    try {
      const r = await fetch(asked.size ? `${path}?${asked}` : path, { method: o.method, headers, body: json?.value });
      const type = r.headers.get('Content-Type') ?? '';
      const said = type.includes('json') ? JSON.stringify(await r.json(), null, 2) : type ? `${type}, ${(await r.blob()).size} bytes` : '';
      answer.textContent = `${r.status} ${r.headers.get('Location') ?? ''}\n${said}`;
    } catch (wrong) { answer.textContent = String(wrong); }
  };
  return [el('h3', {}, 'Ask it', el('span', { class: 'soft' }, ' for real, as whoever is signed in here')), ...fields, json, el('p', {}, el('button', { onclick: send }, `Send ${o.method}`)), answer];
}
/** What has to be there, with nothing in it. */
function example(schema) {
  const of = (s = {}, deep = 0) => {
    if (s.$ref) return of(schemas[last(s.$ref)], deep + 1);
    const one = s.anyOf ?? s.oneOf;
    if (one) return one.some((x) => x.type === 'null') ? null : of(one[0], deep);
    if (s.enum) return s.enum[0];
    if (s.type === 'object') return deep > 6 ? {} : Object.fromEntries(Object.entries(s.properties ?? {}).filter(([name]) => s.required?.includes(name)).map(([name, x]) => [name, of(x, deep + 1)]));
    return { array: [], string: '', integer: 0, number: 0, boolean: false }[s.type] ?? null;
  };
  return JSON.stringify(of(schema), null, 2);
}

const find = document.getElementById('find');
const answer = await fetch('/api/openapi.json');
if (answer.ok) {
  all = await answer.json();
  schemas = all.components.schemas;
  const names = (x, to = new Set()) => { JSON.stringify(x, (k, v) => { if (k === '$ref') to.add(last(v)); return v; }); return to; };
  operations = Object.entries(all.paths).flatMap(([path, methods]) => Object.entries(methods).map(([method, o]) => {
    const at = `${method.toUpperCase()} ${path}`;
    return { ...o, path, method: method.toUpperCase(), at, tag: o.tags?.[0] ?? '', uses: names(o), text: [at, o.operationId, o.description, o['x-permission']].join(' ').toLowerCase() };
  }));
  document.title = document.getElementById('title').textContent = `${all.info.title} ${all.info.version}`;
  find.addEventListener('input', list);
  addEventListener('hashchange', () => { list(); show(); });
  list();
  show();
} else {
  document.getElementById('one').textContent = `The description was refused: ${answer.status}`;
}
