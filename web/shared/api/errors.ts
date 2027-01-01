/**
 * What can go wrong with a request. Each message is for people; `cause` has the rest.
 */
/** The server answered with an error, usually the product's own. */
export class ApiError extends Error {
  override readonly name = 'ApiError';
  readonly status: number;
  readonly code: string;
  /** The rejected input, as a path such as `/cwd`. */
  readonly field: string | null;

  constructor(status: number, code: string, message: string, field: string | null = null) {
    super(message);
    this.status = status;
    this.code = code;
    this.field = field;
  }

  /** It may or may not have happened: repeat with the same ID to find out. */
  get unconfirmed(): boolean {
    return this.status >= 500;
  }
}

/** No answer arrived at all. */
export class NetworkError extends Error {
  override readonly name = 'NetworkError';
}

/** The answer is not what this version of the page expects. */
export class ContractError extends Error {
  override readonly name = 'ContractError';
}

export function unconfirmed(error: unknown): boolean {
  return error instanceof NetworkError || (error instanceof ApiError && error.unconfirmed);
}

export function signedOut(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

/** Whether the product itself said no, so that nothing has happened. */
export const refused = (error: unknown): boolean =>
  error instanceof ApiError && !error.unconfirmed && !signedOut(error);

/** One sentence for people, without codes. */
export function describe(error: unknown): string {
  const known = [ApiError, NetworkError, ContractError].some((type) => error instanceof type);
  return known ? (error as Error).message : 'Something went wrong. Reload the page and try again.';
}

/** Whether what this was about has changed meanwhile. */
export const outdated = (error: unknown): boolean =>
  error instanceof ApiError && error.status === 409;

/** Whether what this was about does not exist. */
export const missing = (error: unknown): boolean =>
  error instanceof ApiError && error.status === 404;
