import { AppShell } from "./app/AppShell";
import { AppStoreProvider } from "./app/store";
import type { LaunchContextResponse } from "./app/types";
import { DialogsProvider } from "./components/dialogs/useDialogs";

type AppProps = {
  launchContext?: LaunchContextResponse | null;
};

export default function App({ launchContext = null }: AppProps) {
  return (
    <AppStoreProvider>
      <DialogsProvider>
        <AppShell launchContext={launchContext} />
      </DialogsProvider>
    </AppStoreProvider>
  );
}
