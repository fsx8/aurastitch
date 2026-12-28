import React from "react";
import { errorMessage } from "./errors";

export type AsyncErrorSink = (message: string | null) => void;

export function useAsyncErrorHandler(onError: AsyncErrorSink) {
  const clearError = React.useCallback(() => {
    onError(null);
  }, [onError]);

  const handleError = React.useCallback(
    (error: unknown) => {
      const message = errorMessage(error);
      onError(message);
      return message;
    },
    [onError],
  );

  const runAsync = React.useCallback(
    async <T>(action: () => Promise<T>, options?: { clear?: boolean }) => {
      if (options?.clear) onError(null);
      try {
        return await action();
      } catch (error) {
        handleError(error);
        return null;
      }
    },
    [handleError, onError],
  );

  return {
    clearError,
    handleError,
    runAsync,
  };
}
