import { MockComb } from '@comb/testing/mock-comb';
import { openApp } from '@comb/testing/render';
import { LINK_KEY } from '@shared/testing/page-server';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

describe('signing in', () => {
  const sign = async ({ user }: ReturnType<typeof openApp>) => {
    await user.type(screen.getByRole('textbox', { name: 'Link' }), `${LINK_KEY}{Enter}`);
    expect(await screen.findByText('Everything is reviewed')).toBeVisible();
  };

  it('asks for Comb’s own link', async () => {
    const app = openApp({ entry: 'signed-out' });
    expect(screen.getByText(/the link that Comb printed/)).toBeVisible();
    expect(screen.getByText('comb web')).toBeVisible();
    await sign(app);
  });

  it('is needed again after Comb was started again', async () => {
    const app = openApp();
    await screen.findByText('Everything is reviewed');
    app.server.key = 'another-key';
    await app.queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    expect(await screen.findByText(/Comb was started again/)).toBeVisible();
    await sign(app);
  });
});

it('says when Comb does not answer, and keeps what it knew', async () => {
  const comb = new MockComb();
  comb.add('components/orders', { title: 'Orders' });
  const { server, queries } = openApp({ path: '/pages', comb });
  await screen.findByRole('link', { name: 'Orders' });
  server.up = false;
  await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
  expect(await screen.findByText(/Is comb web still running/)).toBeVisible();
  expect(screen.getByRole('link', { name: 'Orders' })).toBeVisible();
});

it('says when another command is using this Comb', async () => {
  const { server, queries } = openApp({ path: '/pages' });
  await screen.findByText('This comb is empty');
  const error = { code: 'comb_busy', message: 'Comb is open elsewhere.' };
  server.refuse('/api/questions', 503, error);
  await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
  expect(await screen.findByText(/Another command is using this Comb/)).toBeVisible();
  await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
  await waitFor(() => expect(screen.queryByText(/Another command/)).toBeNull());
});

it('stops when Comb speaks another language', async () => {
  openApp({ prepare: (server) => (server.comb.ask = () => ({ pages: 1 })) });
  expect(await screen.findByText('This page is out of date')).toBeVisible();
});

it('has a way out of an address that does not exist', async () => {
  const { navigation, user } = openApp({ path: '/elsewhere' });
  await user.click(await screen.findByRole('button', { name: 'See all pages' }));
  expect(navigation.path()).toBe('/pages');
});
