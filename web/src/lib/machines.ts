/** A machine's name inside a sentence: "on this computer", "on studio". */
export const onMachine = (name: string): string => `on ${name.replace(/^This /, 'this ')}`;
