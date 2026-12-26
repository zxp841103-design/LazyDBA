import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  detectInitialLocale,
  setActiveLocale,
  t as translateKey,
  tr as translatePair,
  type Locale,
  type MessageKey,
} from "./index";

interface LocaleContextValue {
  locale: Locale;
  isEn: boolean;
  setLocale: (next: Locale) => void;
  toggleLocale: () => void;
  t: (key: MessageKey) => string;
  tr: (zh: string, en: string) => string;
}

const LocaleContext = createContext<LocaleContextValue | null>(null);

export function LocaleProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState<Locale>(() => detectInitialLocale());

  useEffect(() => {
    setActiveLocale(locale);
  }, [locale]);

  const setLocale = useCallback((next: Locale) => {
    setActiveLocale(next);
    setLocaleState(next);
  }, []);

  const toggleLocale = useCallback(() => {
    setLocaleState((prev) => {
      const next: Locale = prev === "zh" ? "en" : "zh";
      setActiveLocale(next);
      return next;
    });
  }, []);

  const value = useMemo<LocaleContextValue>(
    () => ({
      locale,
      isEn: locale === "en",
      setLocale,
      toggleLocale,
      t: (key: MessageKey) => translateKey(locale, key),
      tr: (zh: string, en: string) => translatePair(locale, zh, en),
    }),
    [locale, setLocale, toggleLocale],
  );

  return <LocaleContext.Provider value={value}>{children}</LocaleContext.Provider>;
}

export function useLocale(): LocaleContextValue {
  const ctx = useContext(LocaleContext);
  if (!ctx) {
    // Fallback when used outside LocaleProvider
    const locale = detectInitialLocale();
    return {
      locale,
      isEn: locale === "en",
      setLocale: setActiveLocale,
      toggleLocale: () => {},
      t: (key: MessageKey) => translateKey(locale, key),
      tr: (zh: string, en: string) => translatePair(locale, zh, en),
    };
  }
  return ctx;
}
