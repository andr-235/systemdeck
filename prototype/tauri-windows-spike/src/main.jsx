import React from 'react'
import { createRoot } from 'react-dom/client'
import App from './App.jsx'

// No StrictMode: probe must run exactly once.
createRoot(document.getElementById('root')).render(<App />)
