import { lazy } from 'react'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom'
import Layout from '~/components/Layout'
import Home from '~/pages/Home'

const Models = lazy(() => import('~/pages/Models'))
const Changelog = lazy(() => import('~/pages/Changelog'))
const Docs = lazy(() => import('~/pages/Docs'))

export default function App() {
	return (
		<BrowserRouter basename="/vibe">
			<Routes>
				<Route element={<Layout />}>
					<Route index element={<Home />} />
					<Route path="features" element={<Navigate to="/#features" replace />} />
					<Route path="models" element={<Models />} />
					<Route path="docs" element={<Docs />} />
					<Route path="changelog" element={<Changelog />} />
					<Route path="changelog/:version" element={<Changelog />} />
					<Route path="*" element={<Navigate to="/" replace />} />
				</Route>
			</Routes>
		</BrowserRouter>
	)
}
