import { useEffect, useState } from 'react'
import { Navigate, useNavigate } from 'react-router-dom'

import { TrafficMonitorView } from '../components/developer-traffic-view'
import { useAppState } from '../hooks/use-app-state'

export function DeveloperTrafficPage() {
  const navigate = useNavigate()
  const { settings, trafficStayOnPage, setTrafficStayOnPage } = useAppState()
  const [leaving, setLeaving] = useState(false)

  useEffect(() => () => {
    setTrafficStayOnPage(false)
  }, [setTrafficStayOnPage])

  useEffect(() => {
    if (leaving && !trafficStayOnPage) {
      navigate('/developer')
    }
  }, [leaving, navigate, trafficStayOnPage])

  if (!settings.developerEnabled && !trafficStayOnPage) {
    return <Navigate replace to="/settings" />
  }

  function handleBack() {
    if (!trafficStayOnPage) {
      navigate('/developer')
      return
    }
    setTrafficStayOnPage(false)
    setLeaving(true)
  }

  return (
    <div className="h-full w-full max-w-6xl">
      <TrafficMonitorView mode="page" onBack={handleBack} />
    </div>
  )
}
