import type { Product } from '@shared/page/services';

export const HIVE: Product = {
  id: 'hive',
  name: 'Hive',
  command: 'hivectl web',
  welcome: 'Open your hive',
  reassurance: 'Your agents keep working.',
  link: 'http://127.0.0.1:4483/#key=…',
  logo: {
    viewBox: '-2 -2 38.64 39',
    strokes: [
      {
        path: 'M17.32 0 25.98 5V15L17.32 20 8.66 15V5ZM8.66 15 17.32 20V30L8.66 35 0 30V20ZM25.98 15 34.64 20V30L25.98 35 17.32 30V20Z',
        width: 3,
      },
    ],
  },
};
