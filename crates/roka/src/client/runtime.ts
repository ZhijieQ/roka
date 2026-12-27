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
};

type $Given = Record<string, unknown>;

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
  const go = () => around.send(at, { method, headers, credentials: 'same-origin', ...(sent ? { body: sent.body } : {}) });
  let r = await go();
  // Too fast: nothing was done, and the server says when there is room again. A longer wait (wrong passwords) is his to know of.
  for (let n = 0; n < 3 && r.status === 429; n++) {
    const after = Number(r.headers.get('Retry-After') ?? NaN);
    if (!(after <= 3)) break;
    await new Promise((done) => setTimeout(done, after * 1000));
    r = await go();
  }
  if (r.ok) {
    // An answer that broke off on its way is none.
    const got = await taken(r);
    wanted.delete(what);
    return got;
  }
  const no = (await r.json().catch(() => ({}))) as { code?: string };
  // While he is asked it is the same thing he wants; and a fault on the way (502) says nothing of whether it was done.
  if (no.code === 'confirmation_required' && (await around.confirm())) return ask(method, path, given);
  if (r.status < 500) wanted.delete(what);
  throw new Refused(r.status, no);
}

/** The page this runs in, where it does. */
const page = () => globalThis.document as Document | undefined;
/** The page came over HTTP/1.1: no browser speaks HTTP/2 without a certificate. */
const fewLines = () => (globalThis.location as Location | undefined)?.protocol === 'http:';
/** Told when the page has been out of sight for a while, or when it is to stop: nobody looks at what is heard then, and a browser has
 * no more than six connections to one address over HTTP/1.1, for all its pages together: there it lets go at once, or the next page
 * would wait for these. */
function outOfSight(stop: AbortSignal): { gone: AbortSignal; done: () => void } {
  const it = new AbortController(), shown = page();
  let later: ReturnType<typeof setTimeout> | undefined;
  const look = () => {
    clearTimeout(later);
    if (shown?.hidden) later = setTimeout(() => it.abort(), fewLines() ? 0 : 10_000);
  };
  look();
  shown?.addEventListener('visibilitychange', look, { signal: it.signal });
  stop.addEventListener('abort', () => it.abort(), { signal: it.signal });
  return { gone: it.signal, done: () => (clearTimeout(later), it.abort()) };
}
/** Once the page is in sight, or it is to stop. */
async function inSight(stop: AbortSignal): Promise<void> {
  const shown = page();
  while (shown?.hidden && !stop.aborted)
    await new Promise<void>((on) => {
      shown.addEventListener('visibilitychange', () => on(), { once: true, signal: stop });
      stop.addEventListener('abort', () => on(), { once: true });
    });
}

/** Hears an answer whenever it has become another, until it is told to stop; while the page is out of sight nothing is heard, and once it
 * is back what is true then. A connection that broke off is made again, later each time; where it is not to be had live (a no, or an
 * answer that comes once) nothing more is heard. Says whether the server ended it: asked in the usual way it then says why. */
async function follow(path: string, given: $Given, heard: (answer: unknown) => void, stop: AbortSignal): Promise<boolean> {
  const at = address(path, given);
  for (let wait = 1000; !stop.aborted; wait = Math.min(wait * 2, 30_000)) {
    const { gone, done: over } = outOfSight(stop);
    try {
      const r = await around.send(at, { headers: { Accept: 'text/event-stream' }, credentials: 'same-origin', signal: gone });
      if (r.status < 500 && !r.headers.get('Content-Type')?.startsWith('text/event-stream')) {
        await r.body?.cancel();
        return false;
      }
      if (r.ok && r.body) {
        let rest = '';
        for (const from = r.body.pipeThrough(new TextDecoderStream()).getReader(); ; ) {
          const { value, done } = await from.read();
          if (done) break;
          wait = 1000;
          const events = (rest + value).split('\n\n');
          rest = events.pop() ?? '';
          for (const event of events) {
            const lines = event.split('\n').filter((l) => l.startsWith('data:'));
            if (event.startsWith('event:')) return true;
            if (lines.length) heard(JSON.parse(lines.map((l) => l.slice(5).trimStart()).join('\n')));
          }
        }
      }
    } catch {
      // It broke off, or was told to stop.
    } finally {
      over();
    }
    if (page()?.hidden) {
      await inSight(stop);
      wait = 500;
      continue;
    }
    if (stop.aborted) break;
    await new Promise<void>((on) => {
      const later = setTimeout(on, wait);
      stop.addEventListener('abort', () => (clearTimeout(later), on()), { once: true });
    });
  }
  return false;
}

/** All of a list, page after page: what one page holds is not what there is. For what is known to be few. */
async function every(path: string, given: $Given = {}): Promise<unknown[]> {
  const all: unknown[] = [];
  for (let from: $Given = {}; ; ) {
    const got = (await ask('GET', path, { ...given, ...from })) as { data: unknown[]; page?: number; page_size?: number; next_cursor?: string; next?: string };
    all.push(...got.data);
    if (got.next) from = { after: got.next };
    else if (got.next_cursor) from = { cursor: got.next_cursor };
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
  /** The same as get, and again whenever it has become another; true once the server ended it. */
  follow: follow as unknown as <P extends $At<'GET', { live: true }>>(path: P, asks: $Of<'GET', P>['asks'], heard: (answer: $Of<'GET', P>['gives']) => void, stop: AbortSignal) => Promise<boolean>,
  /** The same for an address that is known only as the program runs: nothing is said of what it takes or gives. */
  any: {
    get: by('GET') as $Anywhere,
    post: by('POST') as $Anywhere,
    put: by('PUT') as $Anywhere,
    patch: by('PATCH') as $Anywhere,
    delete: by('DELETE') as $Anywhere,
    every: every as unknown as <T = unknown>(path: string, given?: $Given) => Promise<T[]>,
    follow: follow as <T = unknown>(path: string, given: $Given, heard: (answer: T) => void, stop: AbortSignal) => Promise<boolean>,
  },
};
