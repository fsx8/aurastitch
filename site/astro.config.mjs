import { defineConfig } from 'astro/config';

export default defineConfig({
  site: 'https://panobella.com',
  output: 'static',
  build: {
    inlineStylesheets: 'auto',
  },
  devToolbar: {
    enabled: false,
  },
});
