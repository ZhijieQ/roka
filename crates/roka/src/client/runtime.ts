/** One field that was not right, by the way to it (`lines.0.quantity`), and what was wrong with it. `given`: what was there, where who
 * asks does not see it before him. */
export type Fault = { field: string; code: string; given?: string | undefined; values?: Values | undefined };

/** What is told with a code, by name: for a page to put into its words for it. */
export type Values = Record<string, unknown>;

/** Why something cannot be done. */
export type WhyNot = { code: string; values?: Values | undefined };

/** An answer that is no: of the business (a code; a reason and the permission that is missing, where it is not his to do), or of the
 * program (`trace`, to find it in its log). */
export class Refused<C extends string = string, T = unknown> extends Error {
  readonly status: number;
  readonly code: C | AnyCode | undefined;
  readonly reason: string | undefined;
  readonly permission: string | undefined;
  readonly faults: Fault[];
  readonly values: Values;
  /** Why not by the rights of those he stands in for, where that is something else. */
  readonly others: WhyNot[];
  /** Which things it is about, where the code speaks of several: each as the code has it. */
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
  /** What is told with this code, where it is the one: `no.told('over_the_limit')?.left`. */
  told<K extends keyof T & string>(code: K): T[K] | undefined {
    return this.code === code ? (this.values as T[K]) : undefined;
  }
}

/** What the program around it gives: who answers (`fetch`, or something in its place), and who asks a person to show anew that it is he
 * and says whether he did. */
export const around = {
  send: ((path, init) => fetch(path, init)) as (path: string, init: RequestInit) => Promise<Response>,
  confirm: (): Promise<boolean> => Promise.resolve(false),
  line: (): $Line | undefined => (globalThis.location && globalThis.WebSocket ? new WebSocket(`${location.origin.replace(/^http/, 'ws')}/api/live`) : undefined),
  brings: (): Record<string, string> => ({}),
  /** What went into the bin by what was just asked for: it can be taken back (POST /api/bin/take-back; `himself`: /api/bin/take-back/himself). */
  deleted: (_: { kind: string; record_id: string; himself: boolean }[]): void => {},
};

type $Given = Record<string, unknown>;
type $Line = Pick<WebSocket, 'readyState' | 'send' | 'close' | 'onopen' | 'onmessage' | 'onclose'>;

/** The address with what stands in it and what is asked. Only what is undefined is not asked for: nothing (`boss_id=`) asks for those that
 * have none, and one that went missing on the way would ask for all. */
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

/** What is sent: as JSON, or a file as it is; with what the same is told by. */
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

// What is wanted and has no answer yet, by what it is, each with the key it was first sent by.
const wanted = new Map<string, string>();

/** Too fast, or too much at once: nothing was done, and the server says when there is room again. A longer wait (wrong passwords) is his to
 * know of. */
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

/** One request. What changes something goes with a key, which belongs to the thing wanted: sent again while no answer has come, it is
 * done once, however often it is pressed; once it was answered, or with something else in it, it is another. One that wants him to show
 * anew that it is he asks him, and goes again once he has. */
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
    // An answer that broke off on its way is none.
    const got = await taken(r), gone = r.headers.get('In-Bin');
    wanted.delete(what);
    if (gone) around.deleted(gone.split(', ').map((one) => { const [it = '', himself] = one.split(';'), at = it.indexOf('/'); return { kind: it.slice(0, at), record_id: it.slice(at + 1), himself: himself === 'himself' }; }));
    if (method !== 'GET' && path.startsWith('/api/auth/')) renew();
    return got;
  }
  const no = (await r.json().catch(() => ({}))) as { code?: string };
  // While he is asked it is the same thing he wants; and a fault on the way (502) says nothing of whether it was done.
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

/** The net was away and is there again: what waited longer and longer waits no more. A line that still seems open may be of before. */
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
  // One that never opened is not made better by an answer: there is something on the way that lets none through.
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

/** No more comes of this one on the line. Whether he may still have it, and why not, is said where it is asked for in the usual way; if he
 * may, it is listened to again a little later, each at a moment of its own. */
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
      // While the line is down he keeps what he has.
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

/** All of a list, page after page: what one page holds is not what there is. For what is known to be few. */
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

/** What is asked for, or a {@link Refused}; `refuses` and `tells` are only there for their types, by which {@link outcome} knows the codes
 * and what is told with them. */
export type Pending<T, C extends string = string, V = unknown> = Promise<T> & { readonly refuses?: C; readonly tells?: V };

/** For whoever does something else for each no, by its code; one that is none of an answer (nothing came back) is thrown all the same. */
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

/** Every address by its method: `api.get('/api/orders/{id}', { id })`. What stands in the address and what is asked behind it are given
 * by their names, what is sent as `body`, the version of the record that was seen as `saw`. */
export const api = {
  get: by('GET') as $Asking<'GET'>,
  post: by('POST') as $Asking<'POST'>,
  put: by('PUT') as $Asking<'PUT'>,
  patch: by('PATCH') as $Asking<'PATCH'>,
  delete: by('DELETE') as $Asking<'DELETE'>,
  /** All of a list, page after page: for what is known to be few. */
  every: every as unknown as <P extends $At<'GET', $Paged>>(path: P, ...asks: $Asks<$Of<'GET', P>>) => Promise<$Of<'GET', P>['gives'] extends { data: (infer T)[] } ? T[] : never>,
  /** The same as get, and again whenever it has become another, until told to stop: what ends on its way is taken up again by itself. Refused, it
   * throws as get does, and is over. `fails`: it cannot be had just now; it is asked for again by itself. */
  follow: follow as unknown as <P extends $At<'GET', { live: true }>>(path: P, asks: $Of<'GET', P>['asks'], heard: (answer: $Of<'GET', P>['gives']) => void, stop: AbortSignal, fails?: $Fails) => Promise<void>,
  /** The same for an address that is known only as the program runs: nothing is said of what it takes or gives. */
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
