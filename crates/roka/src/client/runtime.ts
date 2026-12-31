export type Fault = { field: string; code: string; given?: string | undefined; values?: Values | undefined };

export type Values = Record<string, unknown>;

export type WhyNot = { code: string; values?: Values | undefined };

export class Refused<C extends string = string, T = unknown> extends Error {
  readonly status: number;
  readonly code: C | AnyCode | undefined;
  readonly reason: string | undefined;
  readonly permission: string | undefined;
  readonly faults: Fault[];
  readonly values: Values;
  readonly others: WhyNot[];
  readonly about: Record<string, unknown>[];
  readonly trace: string | undefined;
  constructor(status: number, { code, reason, permission, faults = [], values = {}, others = [], about = [], trace }: { code?: string; reason?: string; permission?: string; faults?: Fault[]; values?: Values; others?: WhyNot[]; about?: Record<string, unknown>[]; trace?: string } = {}) {
    super(code ?? `status ${status}`);
    this.status = status;
    this.code = code as C | undefined;
    this.reason = reason;
    this.permission = permission;
    this.faults = faults;
    this.values = values;
    this.others = others;
    this.about = about;
    this.trace = trace;
  }
  told<K extends keyof T & string>(code: K): T[K] | undefined {
    return this.code === code ? (this.values as T[K]) : undefined;
  }
}

export const around = {
  send: ((path, init) => fetch(path, init)) as (path: string, init: RequestInit) => Promise<Response>,
  confirm: (): Promise<boolean> => Promise.resolve(false),
  line: (): $Line | undefined => (globalThis.location && globalThis.WebSocket ? new WebSocket(`${location.origin.replace(/^http/, 'ws')}/api/live`) : undefined),
  brings: (): Record<string, string> => ({}),
  deleted: (_: { kind: string; record_id: string; himself: boolean }[]): void => {},
};

type $Given = Record<string, unknown>;
type $Line = Pick<WebSocket, 'readyState' | 'send' | 'close' | 'onopen' | 'onmessage' | 'onclose'>;

function address(path: string, { body: _, saw: __, ...given }: $Given): string {
  const at = path.replace(/\{(\w+)\}/g, (_, name: string) => {
    const value = given[name];
    delete given[name];
    if (value === undefined || value === '') throw new Error(`${path} wants ${name}`);
    return encodeURIComponent(String(value));
  });
  const asked = Object.entries(given).flatMap(([name, value]) => (value === undefined ? [] : [[name, String(value)]]));
  return asked.length ? `${at}?${new URLSearchParams(asked)}` : at;
}

function written(body: unknown): { type: string; body: BodyInit; same: string } | undefined {
  if (body === undefined) return undefined;
  if (body instanceof Blob) {
    const at = body instanceof File ? body.lastModified : '';
    return { type: body.type || 'application/octet-stream', body, same: `${body.type} ${body.size} ${at}` };
  }
  const text = JSON.stringify(body);
  return { type: 'application/json', body: text, same: text };
}

async function taken(r: Response): Promise<unknown> {
  if (r.status === 204) return undefined;
  const type = r.headers.get('Content-Type') ?? '';
  if (type.startsWith('application/json')) return r.json();
  const name = /filename\*=UTF-8''([^;]*)/.exec(r.headers.get('Content-Disposition') ?? '')?.[1] ?? '';
  return new File([await r.blob()], decodeURIComponent(name), { type });
}

const wanted = new Map<string, string>();

async function patient(go: () => Promise<Response>, statuses: number[]): Promise<Response> {
  let r = await go();
  for (let n = 0; n < 3 && statuses.includes(r.status); n++) {
    const after = Number(r.headers.get('Retry-After') ?? NaN);
    if (!(after <= 3)) break;
    await new Promise((done) => setTimeout(done, after * 1000));
    r = await go();
  }
  return r;
}

async function ask(method: string, path: string, given: $Given = {}): Promise<unknown> {
  const [at, sent, saw] = [address(path, given), written(given['body'] ?? (method === 'POST' ? {} : undefined)), given['saw']];
  const what = `${method} ${at} ${saw ?? ''} ${sent?.same ?? ''}`;
  const headers: Record<string, string> = {};
  if (sent) headers['Content-Type'] = sent.type;
  if (method !== 'GET') {
    const key = wanted.get(what) ?? crypto.randomUUID();
    wanted.set(what, key);
    headers['Idempotency-Key'] = key;
  }
  if (saw !== undefined) headers['If-Match'] = `"${saw}"`;
  let r: Response;
  try {
    r = await patient(() => around.send(at, { method, headers, credentials: 'same-origin', ...(sent ? { body: sent.body } : {}) }), method === 'GET' ? [429, 503] : [429]);
  } catch (e) {
    away = true;
    throw e;
  }
  if (r.status < 500) isBack();
  if (r.ok) {
    const got = await taken(r), gone = r.headers.get('In-Bin');
    wanted.delete(what);
    if (gone) around.deleted(gone.split(', ').map((one) => { const [it = '', himself] = one.split(';'), at = it.indexOf('/'); return { kind: it.slice(0, at), record_id: it.slice(at + 1), himself: himself === 'himself' }; }));
    if (method !== 'GET' && path.startsWith('/api/auth/')) renew();
    return got;
  }
  const no = (await r.json().catch(() => ({}))) as { code?: string };
  if (no.code === 'confirmation_required' && (await around.confirm())) return ask(method, path, given);
  if (r.status < 500) wanted.delete(what);
  throw new Refused(r.status, no);
}

type $Fails = (no: Refused) => void;
type $Followed = { at: string; heard: (answer: unknown) => void; fails: $Fails; ends: $Fails; told?: { print: string | undefined } | undefined; asked?: Promise<boolean>; later?: ReturnType<typeof setTimeout> };
type $Said = { of: number; print: string; is: unknown } | { of: number; end: { status: number; code?: string } | null };

const followed = new Map<number, $Followed>();
const SOON = 1000, LONGEST = 30_000, SILENT = 44_000, OUT_OF_SIGHT = 10_000, AGAIN = 10_000;
let line: $Line | undefined, count = 0, wait = SOON, stale = false, away = false, watches: unknown;
let later: ReturnType<typeof setTimeout> | undefined, silent: ReturnType<typeof setTimeout> | undefined, unseen: ReturnType<typeof setTimeout> | undefined;

const isOpen = () => line?.readyState === 1;
const page = () => globalThis.document as Document | undefined;
const hidden = () => !!page()?.hidden;
const say = (said: object) => { if (isOpen()) line?.send(JSON.stringify(said)); };
const hear = (n: number, one: $Followed) => {
  clearTimeout(one.later);
  say({ hear: n, at: one.at, ...(one.told?.print && { has: one.told.print }), headers: around.brings() });
};

function watched(): void {
  const shown = page();
  if (!shown || shown === watches) return;
  watches = shown;
  shown.addEventListener('visibilitychange', () => {
    clearTimeout(unseen);
    if (shown.hidden) unseen = setTimeout(letGo, OUT_OF_SIGHT);
    else if (!line) { wait = SOON; connect(); }
  });
  shown.defaultView?.addEventListener('online', again);
}

function again(): void {
  away = false;
  wait = SOON;
  letGo();
  connect();
}
const isBack = () => { if (away) again(); };

function letGo(): void {
  clearTimeout(silent);
  const was = line;
  line = undefined;
  if (!was) return;
  was.onopen = was.onmessage = was.onclose = null;
  was.close();
}

function connect(): void {
  clearTimeout(later);
  later = undefined;
  watched();
  if (line || !followed.size || hidden()) return;
  stale = false;
  const it = (line = around.line());
  if (!it) { lost(false); return; }
  let was = false;
  const lives = () => { clearTimeout(silent); silent = setTimeout(() => lost(was), SILENT); };
  const opens = () => { was = true; away = false; lives(); for (const [n, one] of followed) hear(n, one); };
  it.onopen = opens;
  it.onmessage = ({ data }) => { lives(); wait = SOON; if (data) says(JSON.parse(String(data)) as $Said); };
  it.onclose = () => lost(was);
  lives();
  if (isOpen()) opens();
}

function lost(was: boolean): void {
  letGo();
  if (was) away = true;
  if (!followed.size || hidden()) return;
  const all = wait === LONGEST;
  later = setTimeout(connect, wait * (0.5 + Math.random() / 2));
  wait = Math.min(wait * 2, LONGEST);
  void (async () => {
    const [first] = followed;
    if (!first || (!was && !(await asks(...first)))) return;
    for (const [n, one] of followed) if (all || !one.told) void asks(n, one);
  })();
}

function renew(): void {
  if (!line) return;
  letGo();
  connect();
}

function says(said: $Said): void {
  const one = followed.get(said.of);
  if (!one) return;
  if ('is' in said) { tell(one, said.is, said.print); return; }
  if (said.end?.status === 401) stale = true;
  void ended(said.of, one, said.end?.code !== 'not_live');
}

async function ended(n: number, one: $Followed, live: boolean): Promise<void> {
  const had = await asks(n, one);
  if (followed.get(n) !== one || (!live && had && one.told)) return;
  clearTimeout(one.later);
  one.later = setTimeout(() => { if (stale) renew(); else if (isOpen()) hear(n, one); }, AGAIN * (1 + Math.random()));
}
function tell(one: $Followed, answer: unknown, print: string | undefined): void {
  if (print && one.told?.print === print) return;
  one.told = { print };
  one.heard(answer);
}

function asks(n: number, one: $Followed): Promise<boolean> {
  return (one.asked ??= (async () => {
    const { told } = one, over = () => followed.get(n) !== one || one.told !== told;
    try {
      const r = await patient(() => around.send(one.at, { method: 'GET', headers: {}, credentials: 'same-origin' }), [429, 503]);
      if (r.ok) {
        const answer = await r.json() as unknown;
        if (!over()) tell(one, answer, r.headers.get('ETag')?.replace(/^(?:W\/)?"|"$/g, ''));
        return true;
      }
      const no = new Refused(r.status, (await r.json().catch(() => ({}))) as { code?: string });
      if (over()) return r.status < 500;
      if (r.status < 500 && r.status !== 429) one.ends(no);
      else if (!told || isOpen()) { one.told = undefined; one.fails(no); }
      return r.status < 500;
    } catch {
      return false;
    } finally {
      delete one.asked;
    }
  })());
}

function follow(path: string, given: $Given, heard: (answer: unknown) => void, stop: AbortSignal, fails: $Fails = () => {}): Promise<void> {
  const at = address(path, given), n = ++count;
  return new Promise((done, refused) => {
    if (stop.aborted) { done(); return; }
    const over = () => { clearTimeout(one.later); stop.removeEventListener('abort', leaves); return followed.delete(n); };
    const leaves = () => { say({ leave: n }); over(); done(); };
    const one: $Followed = { at, heard, fails, ends: (no) => { if (over()) refused(no); } };
    stop.addEventListener('abort', leaves);
    followed.set(n, one);
    if (stale) renew();
    if (isOpen()) { hear(n, one); return; }
    if (!line) connect();
    if (!isOpen()) void asks(n, one);
  });
}

async function every(path: string, given: $Given = {}): Promise<unknown[]> {
  const all: unknown[] = [];
  for (let from: $Given = {}; ; ) {
    const got = (await ask('GET', path, { ...given, ...from })) as { data: unknown[]; page?: number; page_size?: number; next_cursor?: string };
    all.push(...got.data);
    if (got.next_cursor) from = { cursor: got.next_cursor };
    else if (got.page && got.page_size && got.data.length >= got.page_size) from = { page: got.page + 1 };
    else return all;
  }
}

export type Pending<T, C extends string = string, V = unknown> = Promise<T> & { readonly refuses?: C; readonly tells?: V };

export async function outcome<T, C extends string, V>(asked: Pending<T, C, V>): Promise<{ done: true; gives: T } | { done: false; no: Refused<C, V> }> {
  try {
    return { done: true, gives: await asked };
  } catch (no) {
    if (no instanceof Refused) return { done: false, no: no as Refused<C, V> };
    throw no;
  }
}

type $At<M extends string, Is = unknown> = { [K in keyof Api]: K extends `${M} ${infer P}` ? (Api[K] extends Is ? P : never) : never }[keyof Api];
type $Of<M extends string, P extends string> = `${M} ${P}` extends infer K ? (K extends keyof Api ? Api[K] : never) : never;
type $Anywhere = <T = unknown>(path: string, given?: $Given) => Promise<T>;
type $Asks<R extends { asks: object }> = object extends R['asks'] ? [asks?: R['asks']] : [asks: R['asks']];
type $Asking<M extends string> = <P extends $At<M>>(path: P, ...asks: $Asks<$Of<M, P>>) => Pending<$Of<M, P>['gives'], $Of<M, P>['refuses'], $Of<M, P> extends { tells: infer V } ? V : object>;
type $Paged = { gives: { data: unknown[] } };

const by = (method: string) => ((path: string, given?: $Given) => ask(method, path, given)) as unknown;

export const api = {
  get: by('GET') as $Asking<'GET'>,
  post: by('POST') as $Asking<'POST'>,
  put: by('PUT') as $Asking<'PUT'>,
  patch: by('PATCH') as $Asking<'PATCH'>,
  delete: by('DELETE') as $Asking<'DELETE'>,
  every: every as unknown as <P extends $At<'GET', $Paged>>(path: P, ...asks: $Asks<$Of<'GET', P>>) => Promise<$Of<'GET', P>['gives'] extends { data: (infer T)[] } ? T[] : never>,
  follow: follow as unknown as <P extends $At<'GET', { live: true }>>(path: P, asks: $Of<'GET', P>['asks'], heard: (answer: $Of<'GET', P>['gives']) => void, stop: AbortSignal, fails?: $Fails) => Promise<void>,
  any: {
    get: by('GET') as $Anywhere,
    post: by('POST') as $Anywhere,
    put: by('PUT') as $Anywhere,
    patch: by('PATCH') as $Anywhere,
    delete: by('DELETE') as $Anywhere,
    every: every as unknown as <T = unknown>(path: string, given?: $Given) => Promise<T[]>,
    follow: follow as <T = unknown>(path: string, given: $Given, heard: (answer: T) => void, stop: AbortSignal, fails?: $Fails) => Promise<void>,
  },
};
