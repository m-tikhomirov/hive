/** The web server's side of the requests, answered from a `MockComb`. */
import type { Command } from '@comb/api/commands';
import { failure, PageServer } from '@shared/testing/page-server';
import type { MockComb } from './mock-comb';

export class MockServer extends PageServer {
  readonly comb: MockComb;

  constructor(comb: MockComb) {
    super();
    this.comb = comb;
  }

  protected async answer(request: Request, [resource]: string[]) {
    switch (resource) {
      case 'session':
        return Response.json({ version: '0.3.0', name: 'orchard' });
      case 'questions': {
        const answer = this.comb.ask((await request.json()) as Record<string, unknown>);
        return answer === null ? unknown() : Response.json(answer);
      }
      case 'commands': {
        const write = (await request.json()) as { id: string; command: Command };
        const refused = this.comb.run(write.id, write.command);
        if (refused === 409) return failure(409, 'conflict', 'The page has another hash now.');
        return refused ? unknown() : Response.json({});
      }
      default:
        return unknown();
    }
  }
}

const unknown = () => failure(404, 'not_found', 'There is no such page.');
