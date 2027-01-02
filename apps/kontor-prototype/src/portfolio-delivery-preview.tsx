import { useState } from "react";
import { createRoot } from "react-dom/client";
import { Linking, Text, View } from "react-native";
import { PortfolioDelivery } from "../../paseo-plugin/client/portfolio-delivery";
import { PortfolioPeriodControl } from "../../paseo-plugin/client/portfolio-period";
import { ALL_WORKSTREAM, type PortfolioDeliveryGoalFilter, type PortfolioDeliveryViewState } from "../../paseo-plugin/client/portfolio-delivery-model";
import { DEFAULT_PORTFOLIO_PERIOD, type PortfolioPeriodSelection } from "../../paseo-plugin/shared/portfolio-period";
import { simulatedTextScale } from "./host/react-native";
import { shellColors, themeName } from "./host/theme";
import { portfolioDeliverySample, type PortfolioDeliverySampleState } from "./fixtures/portfolio-delivery-sample";

const params = new URLSearchParams(location.search);
const requestedState = params.get("evidence");
const evidenceState: PortfolioDeliverySampleState = requestedState === "partial" || requestedState === "stale" || requestedState === "unavailable"
  ? requestedState
  : "complete";
const initialGoal = params.get("goal");
const initialWorkstream = params.get("workstream") ?? ALL_WORKSTREAM;
const requestedFilter = params.get("filter");
const initialFilter: PortfolioDeliveryGoalFilter = requestedFilter === "open" || requestedFilter === "decisions" || requestedFilter === "delivered"
  ? requestedFilter
  : "all";
const sample = portfolioDeliverySample(evidenceState);
const colors = shellColors();
document.documentElement.toggleAttribute("data-large-text", simulatedTextScale > 1.3);
document.documentElement.dataset.theme = themeName;

const TABS = ["Delivery", "Capacity & cost", "Effort & effectiveness"] as const;

function Preview() {
  const [period, setPeriod] = useState<PortfolioPeriodSelection>(DEFAULT_PORTFOLIO_PERIOD);
  const [compare, setCompare] = useState(true);
  const [notice, setNotice] = useState<string | null>(null);
  const [, setView] = useState<PortfolioDeliveryViewState | null>(null);
  const changePeriod = (next: PortfolioPeriodSelection) => {
    setPeriod(next);
    setNotice(null);
  };
  const announceTool = (name: string) => setNotice(`Preview only: ${name} is retained in the host navigation; nothing changed.`);
  return <View testID="portfolio-preview" style={{ minHeight: 900, backgroundColor: colors.surface0, paddingHorizontal: 16, paddingVertical: 16 }}>
    <View style={{ width: "100%", maxWidth: 1240, alignSelf: "center", gap: 12 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 26, lineHeight: 32, fontWeight: "600" }}>Portfolio</Text>
        <View style={{ paddingHorizontal: 9, paddingVertical: 4, borderRadius: 999, backgroundColor: colors.surface2 }}>
          <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Synthetic sample data</Text>
        </View>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
        <View testID="portfolio-preview-tabs" accessible={false} style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, padding: 3, borderRadius: 12, backgroundColor: colors.surface1, borderWidth: 1, borderColor: colors.border, maxWidth: "100%", flexShrink: 1, minWidth: 0 }}>
          {TABS.map((tab, index) => <View key={tab} style={{ paddingHorizontal: 14, paddingVertical: 9, borderRadius: 9, backgroundColor: index === 0 ? colors.surface2 : "transparent", maxWidth: "100%", flexShrink: 1, minWidth: 0 }}>
            <Text style={{ color: index === 0 ? colors.foreground : colors.foregroundMuted, fontSize: 13, lineHeight: 20, fontWeight: index === 0 ? "600" : "400", flexShrink: 1 }}>{tab}</Text>
          </View>)}
        </View>
        <View testID="portfolio-preview-period" style={{ flex: 1, minWidth: 280, maxWidth: 640 }}>
          <PortfolioPeriodControl
            colors={colors}
            selection={period}
            onChange={changePeriod}
            compare={compare}
            onCompareChange={setCompare}
            now={sample.now}
            timeZone={sample.timeZone}
            testID="portfolio-preview-period-control"
          />
        </View>
      </View>
      {notice ? <View testID="portfolio-preview-notice" accessibilityLiveRegion="polite" style={{ padding: 10, borderRadius: 9, borderWidth: 1, borderColor: colors.statusWarning, backgroundColor: colors.surface1 }}>
        <Text style={{ color: colors.statusWarning, fontSize: 13, lineHeight: 20, fontWeight: "600" }}>{notice}</Text>
      </View> : null}
      <PortfolioDelivery
        colors={colors}
        entries={sample.entries}
        reads={sample.reads}
        directory={sample.directory}
        workstreamLabels={sample.workstreamLabels}
        evidence={sample.evidence}
        now={sample.now}
        timeZone={sample.timeZone}
        period={period}
        onPeriodChange={changePeriod}
        compare={compare}
        onCompareChange={setCompare}
        showPeriodControl={false}
        initialView={{ workstream: initialWorkstream, goalFilter: initialFilter, selectedGoalId: initialGoal ?? null }}
        onViewChange={setView}
        onOpenGoal={(goal) => setNotice(`Preview only: ${goal.id} stays selected in Portfolio; the host opens its linked goal.`)}
        onExternalLink={(url) => {
          void Linking.openURL(url);
          setNotice(`Preview only: validated safe source link handed to the host: ${url}`);
        }}
        onOpenTools={{
          capacity: () => announceTool("Capacity & cost"),
          effort: () => announceTool("Effort & effectiveness"),
          tokenomics: () => announceTool("Tokenomics"),
          review: () => announceTool("PR Desk"),
          accountHistory: () => announceTool("Account history"),
        }}
      />
    </View>
  </View>;
}

createRoot(document.getElementById("root")!).render(<Preview />);
