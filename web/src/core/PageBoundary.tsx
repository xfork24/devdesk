import { Component, type ReactNode } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { message } from "./workbench-domain";

export class PageBoundary extends Component<
  { children: (attempt: number) => ReactNode; onManagement: () => void },
  { error: string; attempt: number }
> {
  state = { error: "", attempt: 0 };

  static getDerivedStateFromError(error: unknown) {
    return { error: message(error) || "页面无法载入。" };
  }

  render() {
    if (!this.state.error) return this.props.children(this.state.attempt);
    return (
      <section className="panel">
        <p role="alert">页面无法载入 · {this.state.error}</p>
        <ActionButton
          onClick={() =>
            this.setState(({ attempt }) => ({
              error: "",
              attempt: attempt + 1,
            }))
          }
        >
          重试加载
        </ActionButton>
        <ActionButton onClick={this.props.onManagement}>
          返回领域管理
        </ActionButton>
      </section>
    );
  }
}
