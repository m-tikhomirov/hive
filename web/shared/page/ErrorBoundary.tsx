import { Button } from '@shared/ui/Button';
import { Empty } from '@shared/ui/Page';
import { Component, type ReactNode } from 'react';
import { PageContext } from './services';
import { Stop } from './Stop';

interface Props {
  /** Shown in a part of the page, with everything around it still working. */
  part?: boolean;
  children: ReactNode;
}

export class ErrorBoundary extends Component<Props, { failed: boolean }> {
  static override contextType = PageContext;
  declare context: React.ContextType<typeof PageContext>;
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override render() {
    const { part = false, children } = this.props;
    if (!this.state.failed) return children;
    const reassurance = this.context?.product.reassurance;
    if (!part) return <Stop title="Something went wrong">{reassurance}</Stop>;
    return (
      <Empty title="This part of the page stopped working">
        <span>{reassurance}</span>
        <Button onClick={() => this.setState({ failed: false })}>Try again</Button>
      </Empty>
    );
  }
}
