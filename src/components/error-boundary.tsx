import { Component, type ErrorInfo, type ReactNode } from 'react'
import { AlertTriangle, RotateCcw } from 'lucide-react'
import i18n from '../i18n'
import { Button } from './ui/button'

interface Props {
  children: ReactNode
}

interface State {
  failed: boolean
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { failed: false }

  static getDerivedStateFromError(): State {
    return { failed: true }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('Application render failed', error, info)
  }

  render() {
    if (!this.state.failed) return this.props.children

    return (
      <main className="flex min-h-screen items-center justify-center bg-[hsl(var(--background))] p-6 text-[hsl(var(--text))]">
        <section className="w-full max-w-md text-center">
          <AlertTriangle className="mx-auto h-8 w-8 text-[hsl(var(--danger))]" />
          <h1 className="mt-4 text-lg font-semibold">{i18n.t('appError.title')}</h1>
          <p className="mt-2 text-sm text-[hsl(var(--muted))]">{i18n.t('appError.description')}</p>
          <Button className="mt-5" onClick={() => window.location.reload()}>
            <RotateCcw className="h-4 w-4" />
            {i18n.t('appError.reload')}
          </Button>
        </section>
      </main>
    )
  }
}
