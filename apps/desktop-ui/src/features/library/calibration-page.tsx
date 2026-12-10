/** The Calibration page's route target (G C): the page frame under the Library's source list. */
import { useMessages } from "@/app/preferences"
import { DetailPage } from "@/components/templates/detail-page"

export function CalibrationPage() {
  const m = useMessages()
  return <DetailPage title={m.nav_calibration()} sections={[]} />
}
