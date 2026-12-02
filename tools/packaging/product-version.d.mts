export const cratesReportingProductVersion: Readonly<Record<string, string>>;
export function isProductVersion(value: unknown): value is string;
export function compareVersions(left: string, right: string): number;
export function linuxPackageVersion(value: string): { version: string; epoch: 0; release: '1' };
export function readProductVersion(root: string): string;
export function releaseTags(event?: string, ref?: string, probeTag?: string): string[];
export function checkProductVersion(root: string, ...tags: (string | undefined)[]): { version: string; issues: string[] };
