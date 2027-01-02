/** The same short recording, as it would be said in each language. Shown in the app window on the home page. */
export interface Recording {
	code: string
	name: string
	lines: [string, string, string, string]
}

export const recordings: Recording[] = [
	{ code: 'en', name: 'Grandma’s soup', lines: ['Start with the onions, and don’t rush them.', 'How much salt? Until it tastes right.', 'Your grandfather always said it needed more.', 'It never did.'] },
	{ code: 'es', name: 'La sopa de la abuela', lines: ['Empieza por la cebolla, y sin prisa.', '¿Cuánta sal? Hasta que sepa bien.', 'Tu abuelo siempre decía que le faltaba.', 'Nunca le faltó.'] },
	{ code: 'he', name: 'המרק של סבתא', lines: ['מתחילים מהבצל, ולא ממהרים.', 'כמה מלח? עד שזה טעים.', 'סבא תמיד אמר שחסר.', 'אף פעם לא היה חסר.'] },
	{ code: 'ja', name: 'おばあちゃんのスープ', lines: ['まず玉ねぎから。急がないでね。', '塩の量？おいしくなるまで。', 'おじいちゃんはいつも、足りないって言ってた。', '足りてたのにね。'] },
	{ code: 'fr', name: 'La soupe de mamie', lines: ['Commence par les oignons, sans te presser.', 'Combien de sel ? Jusqu’à ce que ce soit bon.', 'Ton grand-père disait toujours qu’il en manquait.', 'Il n’en manquait jamais.'] },
	{ code: 'de', name: 'Omas Suppe', lines: ['Fang mit den Zwiebeln an, und lass dir Zeit.', 'Wie viel Salz? Bis es schmeckt.', 'Dein Opa hat immer gesagt, es fehlt noch was.', 'Es hat nie gefehlt.'] },
	{ code: 'pt', name: 'A sopa da vovó', lines: ['Comece pela cebola, sem pressa.', 'Quanto sal? Até ficar gostoso.', 'Seu avô sempre dizia que faltava.', 'Nunca faltou.'] },
	{ code: 'ru', name: 'Бабушкин суп', lines: ['Начинай с лука и не торопись.', 'Сколько соли? Пока не станет вкусно.', 'Дедушка всегда говорил, что не хватает.', 'Всегда хватало.'] },
	{ code: 'zh', name: '奶奶的汤', lines: ['先放洋葱，别着急。', '放多少盐？放到好喝为止。', '你爷爷总说不够咸。', '其实从来都够。'] },
	{ code: 'ko', name: '할머니의 수프', lines: ['양파부터 시작해. 서두르지 말고.', '소금은 얼마나? 맛있을 때까지.', '할아버지는 늘 싱겁다고 하셨지.', '한 번도 싱거운 적 없었어.'] },
]
