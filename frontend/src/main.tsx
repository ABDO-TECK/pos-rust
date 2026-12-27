import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/_index.css';
import App from './App';

const THEME_KEY = 'pos_ui_theme';
const savedTheme = localStorage.getItem(THEME_KEY);
if (savedTheme === 'dark') {
  document.documentElement.dataset.theme = 'dark';
}

const rootElement = document.getElementById('root');
if (!rootElement) {
  throw new Error('Root element #root not found');
}

createRoot(rootElement).render(
  <StrictMode>
    <App />
  </StrictMode>
);
