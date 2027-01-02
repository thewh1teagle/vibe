// What `paraglide-js compile` does, except that it never empties the folder first: the command line
// does, and a page the dev server is loading at that moment comes up blank.
import { compile } from '@inlang/paraglide-js'

await compile({
	project: './project.inlang',
	outdir: './src/paraglide',
	emitTsDeclarations: true,
	outputStructure: 'message-modules',
	strategy: ['localStorage', 'preferredLanguage', 'baseLocale'],
	cleanOutdir: false,
})
