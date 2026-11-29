import InstancesListCard from '../cards/InstancesListCard.vue';
import SystemCheckCard from '../cards/SystemCheckCard.vue';
import DoYouKnowCard from '../cards/DoYouKnowCard.vue';
// 主页、尺寸页与拖动浮层使用同一组件，避免预览和实际布局分叉。
export const widgetComponents = { instances: InstancesListCard, system: SystemCheckCard, quiz: DoYouKnowCard };
