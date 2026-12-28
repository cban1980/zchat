//! Emoji shortcodes (`:smile:` style, as used by GitHub and Slack) and helpers
//! for completing and expanding them in chat input and output.

const TABLE: &[(&str, &str)] = &[
    ("+1", "👍"),
    ("-1", "👎"),
    ("100", "💯"),
    ("1234", "🔢"),
    ("8ball", "🎱"),
    ("abc", "🔤"),
    ("airplane", "✈️"),
    ("alarm_clock", "⏰"),
    ("alien", "👽"),
    ("anchor", "⚓"),
    ("anger", "💢"),
    ("angry", "😠"),
    ("anguished", "😧"),
    ("ant", "🐜"),
    ("apple", "🍎"),
    ("art", "🎨"),
    ("astonished", "😲"),
    ("avocado", "🥑"),
    ("baby", "👶"),
    ("baby_chick", "🐤"),
    ("back", "🔙"),
    ("backpack", "🎒"),
    ("bacon", "🥓"),
    ("badminton", "🏸"),
    ("baguette_bread", "🥖"),
    ("balloon", "🎈"),
    ("banana", "🍌"),
    ("bangbang", "‼️"),
    ("bar_chart", "📊"),
    ("baseball", "⚾"),
    ("basket", "🧺"),
    ("basketball", "🏀"),
    ("bat", "🦇"),
    ("bathtub", "🛁"),
    ("battery", "🔋"),
    ("beach_umbrella", "🏖️"),
    ("bear", "🐻"),
    ("bed", "🛏️"),
    ("bee", "🐝"),
    ("beer", "🍺"),
    ("beers", "🍻"),
    ("beetle", "🐞"),
    ("bento", "🍱"),
    ("bike", "🚲"),
    ("billed_cap", "🧢"),
    ("biohazard", "☣️"),
    ("bird", "🐦"),
    ("birthday", "🎂"),
    ("black_flag", "🏴"),
    ("black_heart", "🖤"),
    ("black_nib", "✒️"),
    ("blossom", "🌼"),
    ("blowfish", "🐡"),
    ("blue_heart", "💙"),
    ("blush", "😊"),
    ("boar", "🐗"),
    ("bomb", "💣"),
    ("book", "📖"),
    ("bookmark", "🔖"),
    ("books", "📚"),
    ("boom", "💥"),
    ("boot", "👢"),
    ("bouquet", "💐"),
    ("bow", "🙇"),
    ("boy", "👦"),
    ("brain", "🧠"),
    ("bread", "🍞"),
    ("briefcase", "💼"),
    ("broccoli", "🥦"),
    ("broken_heart", "💔"),
    ("broom", "🧹"),
    ("brown_heart", "🤎"),
    ("bubble_tea", "🧋"),
    ("bug", "🐛"),
    ("bulb", "💡"),
    ("bullettrain_side", "🚄"),
    ("burrito", "🌯"),
    ("bus", "🚌"),
    ("bust_in_silhouette", "👤"),
    ("busts_in_silhouette", "👥"),
    ("butterfly", "🦋"),
    ("cactus", "🌵"),
    ("cake", "🍰"),
    ("calendar", "📅"),
    ("call_me_hand", "🤙"),
    ("calling", "📲"),
    ("camera", "📷"),
    ("camera_flash", "📸"),
    ("camping", "🏕️"),
    ("candle", "🕯️"),
    ("candy", "🍬"),
    ("car", "🚗"),
    ("carrot", "🥕"),
    ("castle", "🏰"),
    ("cat", "🐱"),
    ("cat2", "🐈"),
    ("cd", "💿"),
    ("chains", "⛓️"),
    ("champagne", "🍾"),
    ("chart_with_downwards_trend", "📉"),
    ("chart_with_upwards_trend", "📈"),
    ("check", "✔️"),
    ("checkered_flag", "🏁"),
    ("cheese", "🧀"),
    ("cherries", "🍒"),
    ("cherry_blossom", "🌸"),
    ("chess_pawn", "♟️"),
    ("chicken", "🐔"),
    ("chocolate_bar", "🍫"),
    ("chopsticks", "🥢"),
    ("clap", "👏"),
    ("clapper", "🎬"),
    ("clinking_glasses", "🥂"),
    ("clipboard", "📋"),
    ("clock", "🕰️"),
    ("clock1", "\u{1F550}"),
    ("clock10", "\u{1F559}"),
    ("clock11", "\u{1F55A}"),
    ("clock12", "\u{1F55B}"),
    ("clock2", "\u{1F551}"),
    ("clock3", "\u{1F552}"),
    ("clock4", "\u{1F553}"),
    ("clock5", "\u{1F554}"),
    ("clock6", "\u{1F555}"),
    ("clock7", "\u{1F556}"),
    ("clock8", "\u{1F557}"),
    ("clock9", "\u{1F558}"),
    ("closed_lock_with_key", "🔐"),
    ("cloud", "☁️"),
    ("cloud_with_rain", "🌧️"),
    ("clown_face", "🤡"),
    ("cocktail", "🍸"),
    ("coconut", "🥥"),
    ("coffee", "☕"),
    ("cold_face", "🥶"),
    ("cold_sweat", "😰"),
    ("compass", "🧭"),
    ("computer", "💻"),
    ("confetti_ball", "🎊"),
    ("confounded", "😖"),
    ("confused", "😕"),
    ("construction", "🚧"),
    ("cookie", "🍪"),
    ("cool", "🆒"),
    ("corn", "🌽"),
    ("couple", "👫"),
    ("cow", "🐮"),
    ("cowboy_hat_face", "🤠"),
    ("crab", "🦀"),
    ("crayon", "🖍️"),
    ("credit_card", "💳"),
    ("croissant", "🥐"),
    ("crossed_fingers", "🤞"),
    ("crossed_flags", "🎌"),
    ("crown", "👑"),
    ("cry", "😢"),
    ("crying_cat_face", "😿"),
    ("cucumber", "🥒"),
    ("cup_with_straw", "🥤"),
    ("cupcake", "🧁"),
    ("cupid", "💘"),
    ("curry", "🍛"),
    ("cursing_face", "🤬"),
    ("dancer", "💃"),
    ("dark_sunglasses", "🕶️"),
    ("dart", "🎯"),
    ("dash", "💨"),
    ("date", "📆"),
    ("deciduous_tree", "🌳"),
    ("deer", "🦌"),
    ("desktop_computer", "🖥️"),
    ("disappointed", "😞"),
    ("disappointed_relieved", "😥"),
    ("disguised_face", "🥸"),
    ("dizzy", "💫"),
    ("dizzy_face", "😵"),
    ("dna", "🧬"),
    ("dog", "🐶"),
    ("dog2", "🐕"),
    ("dollar", "💵"),
    ("dolphin", "🐬"),
    ("door", "🚪"),
    ("doughnut", "🍩"),
    ("dove", "🕊️"),
    ("dragon", "🐉"),
    ("dragon_face", "🐲"),
    ("dress", "👗"),
    ("drooling_face", "🤤"),
    ("drum", "🥁"),
    ("duck", "🦆"),
    ("dumpling", "🥟"),
    ("dvd", "📀"),
    ("eagle", "🦅"),
    ("ear", "👂"),
    ("earth_africa", "🌍"),
    ("earth_americas", "🌎"),
    ("earth_asia", "🌏"),
    ("egg", "🥚"),
    ("eggplant", "🍆"),
    ("eight", "\u{38}\u{FE0F}\u{20E3}"),
    ("electric_plug", "🔌"),
    ("elephant", "🐘"),
    ("email", "📧"),
    ("end", "🔚"),
    ("envelope", "✉️"),
    ("euro", "💶"),
    ("evergreen_tree", "🌲"),
    ("exclamation", "❗"),
    ("exploding_head", "🤯"),
    ("expressionless", "😑"),
    ("eye", "👁️"),
    ("eyeglasses", "👓"),
    ("eyes", "👀"),
    ("face_with_hand_over_mouth", "🤭"),
    ("face_with_head_bandage", "🤕"),
    ("face_with_thermometer", "🤒"),
    ("facepalm", "🤦"),
    ("factory", "🏭"),
    ("fallen_leaf", "🍂"),
    ("family", "👨\u{200D}👩\u{200D}👦"),
    ("fearful", "😨"),
    ("ferris_wheel", "🎡"),
    ("file_folder", "📁"),
    ("fire", "🔥"),
    ("fire_extinguisher", "🧯"),
    ("fish", "🐟"),
    ("fist", "✊"),
    ("five", "\u{35}\u{FE0F}\u{20E3}"),
    ("flag_ae", "\u{1F1E6}\u{1F1EA}"),
    ("flag_ar", "\u{1F1E6}\u{1F1F7}"),
    ("flag_at", "\u{1F1E6}\u{1F1F9}"),
    ("flag_au", "\u{1F1E6}\u{1F1FA}"),
    ("flag_be", "\u{1F1E7}\u{1F1EA}"),
    ("flag_bg", "\u{1F1E7}\u{1F1EC}"),
    ("flag_br", "\u{1F1E7}\u{1F1F7}"),
    ("flag_ca", "\u{1F1E8}\u{1F1E6}"),
    ("flag_ch", "\u{1F1E8}\u{1F1ED}"),
    ("flag_cl", "\u{1F1E8}\u{1F1F1}"),
    ("flag_cn", "\u{1F1E8}\u{1F1F3}"),
    ("flag_co", "\u{1F1E8}\u{1F1F4}"),
    ("flag_cz", "\u{1F1E8}\u{1F1FF}"),
    ("flag_de", "\u{1F1E9}\u{1F1EA}"),
    ("flag_dk", "\u{1F1E9}\u{1F1F0}"),
    ("flag_eg", "\u{1F1EA}\u{1F1EC}"),
    ("flag_es", "\u{1F1EA}\u{1F1F8}"),
    ("flag_fi", "\u{1F1EB}\u{1F1EE}"),
    ("flag_fr", "\u{1F1EB}\u{1F1F7}"),
    ("flag_gb", "\u{1F1EC}\u{1F1E7}"),
    ("flag_gr", "\u{1F1EC}\u{1F1F7}"),
    ("flag_hk", "\u{1F1ED}\u{1F1F0}"),
    ("flag_hu", "\u{1F1ED}\u{1F1FA}"),
    ("flag_id", "\u{1F1EE}\u{1F1E9}"),
    ("flag_ie", "\u{1F1EE}\u{1F1EA}"),
    ("flag_il", "\u{1F1EE}\u{1F1F1}"),
    ("flag_in", "\u{1F1EE}\u{1F1F3}"),
    ("flag_ir", "\u{1F1EE}\u{1F1F7}"),
    ("flag_is", "\u{1F1EE}\u{1F1F8}"),
    ("flag_it", "\u{1F1EE}\u{1F1F9}"),
    ("flag_jp", "\u{1F1EF}\u{1F1F5}"),
    ("flag_ke", "\u{1F1F0}\u{1F1EA}"),
    ("flag_kr", "\u{1F1F0}\u{1F1F7}"),
    ("flag_mx", "\u{1F1F2}\u{1F1FD}"),
    ("flag_my", "\u{1F1F2}\u{1F1FE}"),
    ("flag_ng", "\u{1F1F3}\u{1F1EC}"),
    ("flag_nl", "\u{1F1F3}\u{1F1F1}"),
    ("flag_no", "\u{1F1F3}\u{1F1F4}"),
    ("flag_nz", "\u{1F1F3}\u{1F1FF}"),
    ("flag_pe", "\u{1F1F5}\u{1F1EA}"),
    ("flag_ph", "\u{1F1F5}\u{1F1ED}"),
    ("flag_pk", "\u{1F1F5}\u{1F1F0}"),
    ("flag_pl", "\u{1F1F5}\u{1F1F1}"),
    ("flag_pt", "\u{1F1F5}\u{1F1F9}"),
    ("flag_ro", "\u{1F1F7}\u{1F1F4}"),
    ("flag_ru", "\u{1F1F7}\u{1F1FA}"),
    ("flag_sa", "\u{1F1F8}\u{1F1E6}"),
    ("flag_se", "\u{1F1F8}\u{1F1EA}"),
    ("flag_sg", "\u{1F1F8}\u{1F1EC}"),
    ("flag_sk", "\u{1F1F8}\u{1F1F0}"),
    ("flag_th", "\u{1F1F9}\u{1F1ED}"),
    ("flag_tr", "\u{1F1F9}\u{1F1F7}"),
    ("flag_tw", "\u{1F1F9}\u{1F1FC}"),
    ("flag_ua", "\u{1F1FA}\u{1F1E6}"),
    ("flag_us", "\u{1F1FA}\u{1F1F8}"),
    ("flag_vn", "\u{1F1FB}\u{1F1F3}"),
    ("flag_za", "\u{1F1FF}\u{1F1E6}"),
    ("flamingo", "🦩"),
    ("flashlight", "🔦"),
    ("floppy_disk", "💾"),
    ("flushed", "😳"),
    ("fog", "🌫️"),
    ("football", "🏈"),
    ("footprints", "👣"),
    ("fork_and_knife", "🍴"),
    ("fountain", "⛲"),
    ("fountain_pen", "🖋️"),
    ("four", "\u{34}\u{FE0F}\u{20E3}"),
    ("four_leaf_clover", "🍀"),
    ("fox_face", "🦊"),
    ("free", "🆓"),
    ("fried_egg", "🍳"),
    ("fries", "🍟"),
    ("frog", "🐸"),
    ("frowning_face", "☹️"),
    ("fuelpump", "⛽"),
    ("full_moon", "🌕"),
    ("game_die", "🎲"),
    ("gear", "⚙️"),
    ("gem", "💎"),
    ("ghost", "👻"),
    ("gift", "🎁"),
    ("gift_heart", "💝"),
    ("giraffe", "🦒"),
    ("girl", "👧"),
    ("globe_with_meridians", "🌐"),
    ("golf", "⛳"),
    ("gorilla", "🦍"),
    ("grapes", "🍇"),
    ("green_apple", "🍏"),
    ("green_heart", "💚"),
    ("grey_exclamation", "❕"),
    ("grey_question", "❔"),
    ("grimacing", "😬"),
    ("grin", "😁"),
    ("grinning", "😀"),
    ("guitar", "🎸"),
    ("hamburger", "🍔"),
    ("hammer", "🔨"),
    ("hammer_and_wrench", "🛠️"),
    ("hamster", "🐹"),
    ("handbag", "👜"),
    ("handshake", "🤝"),
    ("hash", "\u{23}\u{FE0F}\u{20E3}"),
    ("hatching_chick", "🐣"),
    ("headphones", "🎧"),
    ("hear_no_evil", "🙉"),
    ("heart", "❤️"),
    ("heart_eyes", "😍"),
    ("heart_eyes_cat", "😻"),
    ("heartbeat", "💓"),
    ("heartpulse", "💗"),
    ("hearts", "♥️"),
    ("heavy_check_mark", "✔️"),
    ("heavy_division_sign", "➗"),
    ("heavy_heart_exclamation", "❣️"),
    ("heavy_minus_sign", "➖"),
    ("heavy_multiplication_x", "✖️"),
    ("heavy_plus_sign", "➕"),
    ("hedgehog", "🦔"),
    ("helicopter", "🚁"),
    ("herb", "🌿"),
    ("hibiscus", "🌺"),
    ("high_heel", "👠"),
    ("honey_pot", "🍯"),
    ("horse", "🐴"),
    ("hospital", "🏥"),
    ("hot_face", "🥵"),
    ("hot_pepper", "🌶️"),
    ("hotdog", "🌭"),
    ("hourglass", "⌛"),
    ("hourglass_flowing_sand", "⏳"),
    ("house", "🏠"),
    ("hugging_face", "🤗"),
    ("hugs", "🤗"),
    ("hushed", "😯"),
    ("ice_cube", "🧊"),
    ("icecream", "🍦"),
    ("id", "🆔"),
    ("imp", "👿"),
    ("inbox_tray", "📥"),
    ("incoming_envelope", "📨"),
    ("infinity", "♾️"),
    ("innocent", "😇"),
    ("interrobang", "⁉️"),
    ("iphone", "📱"),
    ("jack_o_lantern", "🎃"),
    ("jeans", "👖"),
    ("jigsaw", "🧩"),
    ("joy", "😂"),
    ("joy_cat", "😹"),
    ("joystick", "🕹️"),
    ("key", "🔑"),
    ("keyboard", "⌨️"),
    ("keycap_ten", "🔟"),
    ("kissing", "😗"),
    ("kissing_cat", "😽"),
    ("kissing_closed_eyes", "😚"),
    ("kissing_heart", "😘"),
    ("kissing_smiling_eyes", "😙"),
    ("kiwi_fruit", "🥝"),
    ("koala", "🐨"),
    ("label", "🏷️"),
    ("laughing", "😆"),
    ("leaves", "🍃"),
    ("ledger", "📒"),
    ("lemon", "🍋"),
    ("lettuce", "🥬"),
    ("link", "🔗"),
    ("lion", "🦁"),
    ("lips", "👄"),
    ("lizard", "🦎"),
    ("lobster", "🦞"),
    ("lock", "🔒"),
    ("lock_with_ink_pen", "🔏"),
    ("lollipop", "🍭"),
    ("luggage", "🧳"),
    ("lying_face", "🤥"),
    ("mag", "🔍"),
    ("mag_right", "🔎"),
    ("mage", "🧙"),
    ("magnet", "🧲"),
    ("mailbox", "📫"),
    ("man", "👨"),
    ("man_astronaut", "👨\u{200D}🚀"),
    ("man_cook", "👨\u{200D}🍳"),
    ("man_dancing", "🕺"),
    ("man_facepalming", "🤦\u{200D}♂️"),
    ("man_firefighter", "👨\u{200D}🚒"),
    ("man_mechanic", "👨\u{200D}🔧"),
    ("man_scientist", "👨\u{200D}🔬"),
    ("man_shrugging", "🤷\u{200D}♂️"),
    ("man_student", "👨\u{200D}🎓"),
    ("man_technologist", "👨\u{200D}💻"),
    ("mango", "🥭"),
    ("map", "🗺️"),
    ("maple_leaf", "🍁"),
    ("mask", "😷"),
    ("medal_sports", "🏅"),
    ("memo", "📝"),
    ("metal", "🤘"),
    ("metro", "🚇"),
    ("microbe", "🦠"),
    ("microphone", "🎤"),
    ("microscope", "🔬"),
    ("middle_finger", "🖕"),
    ("milk_glass", "🥛"),
    ("money_mouth_face", "🤑"),
    ("moneybag", "💰"),
    ("monkey_face", "🐵"),
    ("monocle_face", "🧐"),
    ("moon", "🌙"),
    ("motorcycle", "🏍️"),
    ("mountain", "🏔️"),
    ("mouse", "🐭"),
    ("mouse2", "🐁"),
    ("mouse_computer", "🖱️"),
    ("movie_camera", "🎥"),
    ("muscle", "💪"),
    ("mushroom", "🍄"),
    ("musical_keyboard", "🎹"),
    ("musical_note", "🎵"),
    ("nail_care", "💅"),
    ("national_park", "🏞️"),
    ("nauseated_face", "🤢"),
    ("necktie", "👔"),
    ("negative_squared_cross_mark", "❎"),
    ("nerd_face", "🤓"),
    ("neutral_face", "😐"),
    ("new", "🆕"),
    ("new_moon", "🌑"),
    ("newspaper", "📰"),
    ("nine", "\u{39}\u{FE0F}\u{20E3}"),
    ("ninja", "🥷"),
    ("no_entry", "⛔"),
    ("no_entry_sign", "🚫"),
    ("no_mouth", "😶"),
    ("nose", "👃"),
    ("notebook", "📓"),
    ("notes", "🎶"),
    ("nut_and_bolt", "🔩"),
    ("ocean", "🌊"),
    ("octopus", "🐙"),
    ("office", "🏢"),
    ("ok_hand", "👌"),
    ("old_key", "🗝️"),
    ("older_man", "👴"),
    ("older_woman", "👵"),
    ("on", "🔛"),
    ("one", "\u{31}\u{FE0F}\u{20E3}"),
    ("open_file_folder", "📂"),
    ("open_mouth", "😮"),
    ("orange_heart", "🧡"),
    ("otter", "🦦"),
    ("outbox_tray", "📤"),
    ("owl", "🦉"),
    ("package", "📦"),
    ("page_facing_up", "📄"),
    ("page_with_curl", "📃"),
    ("paintbrush", "🖌️"),
    ("palm_tree", "🌴"),
    ("pancakes", "🥞"),
    ("panda_face", "🐼"),
    ("paperclip", "📎"),
    ("parrot", "🦜"),
    ("partying_face", "🥳"),
    ("paw_prints", "🐾"),
    ("peace", "☮️"),
    ("peach", "🍑"),
    ("peacock", "🦚"),
    ("pear", "🍐"),
    ("pen", "🖊️"),
    ("pencil", "✏️"),
    ("pencil2", "✏️"),
    ("penguin", "🐧"),
    ("pensive", "😔"),
    ("performing_arts", "🎭"),
    ("persevere", "😣"),
    ("petri_dish", "🧫"),
    ("phone", "☎️"),
    ("pick", "⛏️"),
    ("pie", "🥧"),
    ("pig", "🐷"),
    ("pill", "💊"),
    ("pineapple", "🍍"),
    ("ping_pong", "🏓"),
    ("pirate_flag", "🏴\u{200D}☠️"),
    ("pizza", "🍕"),
    ("plate_with_cutlery", "🍽️"),
    ("pleading_face", "🥺"),
    ("point_down", "👇"),
    ("point_left", "👈"),
    ("point_right", "👉"),
    ("point_up", "☝️"),
    ("point_up_2", "👆"),
    ("poodle", "🐩"),
    ("poop", "💩"),
    ("popcorn", "🍿"),
    ("potato", "🥔"),
    ("pound", "💷"),
    ("pouting_cat", "😾"),
    ("pray", "🙏"),
    ("pretzel", "🥨"),
    ("printer", "🖨️"),
    ("punch", "👊"),
    ("purple_heart", "💜"),
    ("purse", "👛"),
    ("pushpin", "📌"),
    ("question", "❓"),
    ("rabbit", "🐰"),
    ("rabbit2", "🐇"),
    ("radio", "📻"),
    ("radioactive", "☢️"),
    ("rage", "😡"),
    ("rain", "🌧️"),
    ("rainbow", "🌈"),
    ("rainbow_flag", "🏳️\u{200D}🌈"),
    ("raised_eyebrow", "🤨"),
    ("raised_hand", "✋"),
    ("raised_hands", "🙌"),
    ("ramen", "🍜"),
    ("rat", "🐀"),
    ("recycle", "♻️"),
    ("relaxed", "☺️"),
    ("relieved", "😌"),
    ("revolving_hearts", "💞"),
    ("rhino", "🦏"),
    ("rice", "🍚"),
    ("rice_ball", "🍙"),
    ("ring", "💍"),
    ("robot", "🤖"),
    ("rocket", "🚀"),
    ("rofl", "🤣"),
    ("roll_eyes", "🙄"),
    ("roll_of_paper", "🧻"),
    ("roller_coaster", "🎢"),
    ("rooster", "🐓"),
    ("rose", "🌹"),
    ("round_pushpin", "📍"),
    ("rugby_football", "🏉"),
    ("runner", "🏃"),
    ("running_shirt_with_sash", "🎽"),
    ("sailboat", "⛵"),
    ("sake", "🍶"),
    ("salad", "🥗"),
    ("sandwich", "🥪"),
    ("satellite", "🛰️"),
    ("satellite_antenna", "📡"),
    ("satisfied", "😆"),
    ("sauropod", "🦕"),
    ("saxophone", "🎷"),
    ("scales", "⚖️"),
    ("school", "🏫"),
    ("scissors", "✂️"),
    ("scorpion", "🦂"),
    ("scream", "😱"),
    ("scream_cat", "🙀"),
    ("scroll", "📜"),
    ("see_no_evil", "🙈"),
    ("seedling", "🌱"),
    ("selfie", "🤳"),
    ("seven", "\u{37}\u{FE0F}\u{20E3}"),
    ("shark", "🦈"),
    ("shell", "🐚"),
    ("shield", "🛡️"),
    ("ship", "🚢"),
    ("shirt", "👕"),
    ("shopping_bags", "🛍️"),
    ("shopping_cart", "🛒"),
    ("shower", "🚿"),
    ("shrimp", "🦐"),
    ("shrug", "🤷"),
    ("shushing_face", "🤫"),
    ("six", "\u{36}\u{FE0F}\u{20E3}"),
    ("ski", "🎿"),
    ("skull", "💀"),
    ("skull_and_crossbones", "☠️"),
    ("sleeping", "😴"),
    ("sleepy", "😪"),
    ("slightly_frowning_face", "🙁"),
    ("slightly_smiling_face", "🙂"),
    ("sloth", "🦥"),
    ("smile", "😄"),
    ("smile_cat", "😸"),
    ("smiley", "😃"),
    ("smiley_cat", "😺"),
    ("smiling_imp", "😈"),
    ("smirk", "😏"),
    ("smirk_cat", "😼"),
    ("snail", "🐌"),
    ("snake", "🐍"),
    ("sneakers", "👟"),
    ("sneezing_face", "🤧"),
    ("snowflake", "❄️"),
    ("snowman", "⛄"),
    ("snowman_with_snow", "☃️"),
    ("soap", "🧼"),
    ("sob", "😭"),
    ("soccer", "⚽"),
    ("soon", "🔜"),
    ("sos", "🆘"),
    ("space_invader", "👾"),
    ("spaghetti", "🍝"),
    ("sparkles", "✨"),
    ("sparkling_heart", "💖"),
    ("speak_no_evil", "🙊"),
    ("speech_balloon", "💬"),
    ("spider", "🕷️"),
    ("spiral_calendar", "🗓️"),
    ("sponge", "🧽"),
    ("spoon", "🥄"),
    ("squid", "🦑"),
    ("star", "⭐"),
    ("star2", "🌟"),
    ("star_struck", "🤩"),
    ("statue_of_liberty", "🗽"),
    ("stop_sign", "🛑"),
    ("stopwatch", "⏱️"),
    ("straight_ruler", "📏"),
    ("strawberry", "🍓"),
    ("stuck_out_tongue", "😛"),
    ("stuck_out_tongue_closed_eyes", "😝"),
    ("stuck_out_tongue_winking_eye", "😜"),
    ("sun", "☀️"),
    ("sun_with_face", "🌞"),
    ("sunflower", "🌻"),
    ("sunglasses", "😎"),
    ("sushi", "🍣"),
    ("swan", "🦢"),
    ("sweat", "😓"),
    ("sweat_drops", "💦"),
    ("sweat_smile", "😅"),
    ("sweet_potato", "🍠"),
    ("syringe", "💉"),
    ("t_rex", "🦖"),
    ("taco", "🌮"),
    ("tada", "🎉"),
    ("tangerine", "🍊"),
    ("taxi", "🚕"),
    ("tea", "🍵"),
    ("telephone_receiver", "📞"),
    ("telescope", "🔭"),
    ("tennis", "🎾"),
    ("tent", "⛺"),
    ("test_tube", "🧪"),
    ("thermometer", "🌡️"),
    ("thinking", "🤔"),
    ("thought_balloon", "💭"),
    ("three", "\u{33}\u{FE0F}\u{20E3}"),
    ("thumbsdown", "👎"),
    ("thumbsup", "👍"),
    ("thunder_cloud_and_rain", "⛈️"),
    ("tiger", "🐯"),
    ("timer_clock", "⏲️"),
    ("tired_face", "😫"),
    ("toilet", "🚽"),
    ("tokyo_tower", "🗼"),
    ("tomato", "🍅"),
    ("tongue", "👅"),
    ("toolbox", "🧰"),
    ("top", "🔝"),
    ("tophat", "🎩"),
    ("tornado", "🌪️"),
    ("traffic_light", "🚥"),
    ("train", "🚆"),
    ("transgender_flag", "🏳️\u{200D}⚧️"),
    ("triangular_flag_on_post", "🚩"),
    ("triangular_ruler", "📐"),
    ("triumph", "😤"),
    ("trophy", "🏆"),
    ("tropical_drink", "🍹"),
    ("tropical_fish", "🐠"),
    ("trumpet", "🎺"),
    ("tulip", "🌷"),
    ("tumbler_glass", "🥃"),
    ("turkey", "🦃"),
    ("turtle", "🐢"),
    ("tv", "📺"),
    ("two", "\u{32}\u{FE0F}\u{20E3}"),
    ("two_hearts", "💕"),
    ("umbrella", "☂️"),
    ("umbrella_with_rain_drops", "☔"),
    ("unamused", "😒"),
    ("unicorn", "🦄"),
    ("unlock", "🔓"),
    ("up", "🆙"),
    ("upside_down_face", "🙃"),
    ("v", "✌️"),
    ("vampire", "🧛"),
    ("vertical_traffic_light", "🚦"),
    ("video_game", "🎮"),
    ("violin", "🎻"),
    ("volcano", "🌋"),
    ("volleyball", "🏐"),
    ("vomiting_face", "🤮"),
    ("vs", "🆚"),
    ("warning", "⚠️"),
    ("wastebasket", "🗑️"),
    ("watch", "⌚"),
    ("watermelon", "🍉"),
    ("wave", "👋"),
    ("weary", "😩"),
    ("whale", "🐳"),
    ("whale2", "🐋"),
    ("white_check_mark", "✅"),
    ("white_flag", "🏳️"),
    ("white_heart", "🤍"),
    ("wind_face", "🌬️"),
    ("wine_glass", "🍷"),
    ("wink", "😉"),
    ("wolf", "🐺"),
    ("woman", "👩"),
    ("woman_astronaut", "👩\u{200D}🚀"),
    ("woman_cook", "👩\u{200D}🍳"),
    ("woman_facepalming", "🤦\u{200D}♀️"),
    ("woman_scientist", "👩\u{200D}🔬"),
    ("woman_shrugging", "🤷\u{200D}♀️"),
    ("woman_student", "👩\u{200D}🎓"),
    ("woman_technologist", "👩\u{200D}💻"),
    ("womans_hat", "👒"),
    ("woozy_face", "🥴"),
    ("worried", "😟"),
    ("wrench", "🔧"),
    ("writing_hand", "✍️"),
    ("x", "❌"),
    ("yawning_face", "🥱"),
    ("yellow_heart", "💛"),
    ("yen", "💴"),
    ("yin_yang", "☯️"),
    ("yum", "😋"),
    ("zany_face", "🤪"),
    ("zap", "⚡"),
    ("zebra", "🦓"),
    ("zero", "\u{30}\u{FE0F}\u{20E3}"),
    ("zipper_mouth_face", "🤐"),
    ("zombie", "🧟"),
    ("zzz", "💤"),
];

/// Sorted by shortcode: (shortcode without colons, emoji)
static SHORTCODES: &[(&str, &str)] = TABLE;

/// Maximum number of entries returned by [`complete`].
const MAX_COMPLETIONS: usize = 50;

/// Bytes allowed inside a shortcode.
fn is_code_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'+' || b == b'-'
}

/// Whether the bytes start with a URL scheme that must be left untouched.
fn starts_with_scheme(b: &[u8]) -> bool {
    const SCHEMES: [&[u8]; 3] = [b"http://", b"https://", b"ftp://"];
    SCHEMES
        .iter()
        .any(|s| b.len() >= s.len() && b[..s.len()].eq_ignore_ascii_case(s))
}

/// Looks up the emoji for a shortcode given without colons (case-insensitive).
pub fn lookup(code: &str) -> Option<&'static str> {
    let lower = code.to_ascii_lowercase();
    SHORTCODES
        .binary_search_by(|&(k, _)| k.cmp(lower.as_str()))
        .ok()
        .map(|i| SHORTCODES[i].1)
}

/// Returns up to 50 `(shortcode, emoji)` pairs whose shortcode starts with
/// `prefix` (case-insensitive, no leading colon), in sorted order.
pub fn complete(prefix: &str) -> Vec<(&'static str, &'static str)> {
    let lower = prefix.to_ascii_lowercase();
    let start = SHORTCODES.partition_point(|&(k, _)| k < lower.as_str());
    SHORTCODES[start..]
        .iter()
        .take_while(|&&(k, _)| k.starts_with(lower.as_str()))
        .take(MAX_COMPLETIONS)
        .copied()
        .collect()
}

/// Emoji whose name contains `part`, those that start with it first.
pub fn search(part: &str) -> Vec<(&'static str, &'static str)> {
    let lower = part.to_ascii_lowercase();
    let mut out = complete(&lower);
    out.extend(
        SHORTCODES
            .iter()
            .filter(|(k, _)| !k.starts_with(&lower) && k.contains(&lower)),
    );
    out.truncate(MAX_COMPLETIONS);
    out
}

/// The `:name` being typed at the end of `text`, if any: where its colon is
/// and the name (two characters or more, so `:D` and `:p` are left alone).
pub fn typed(text: &str) -> Option<(usize, &str)> {
    let colon = text.rfind(':')?;
    let name = &text[colon + 1..];
    (name.len() >= 2 && name.bytes().all(is_code_byte) && opens(text, colon))
        .then_some((colon, name))
}

/// If `text` ends with a complete `:name:`, where it starts and its emoji.
pub fn finished(text: &str) -> Option<(usize, &'static str)> {
    let body = text.strip_suffix(':')?;
    let colon = body.rfind(':')?;
    let emoji = lookup(&body[colon + 1..])?;
    opens(text, colon).then_some((colon, emoji))
}

/// Can the colon at `at` open a shortcode? Not in a link, a time
/// (`12:30:45`) or a word (`std::fire`).
fn opens(text: &str, at: usize) -> bool {
    let before = &text[..at];
    let word = before
        .rfind(char::is_whitespace)
        .map_or(before, |i| &before[i..]);
    !word.contains("://")
        && !before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == ':' || c == '_')
}

/// Replaces every `:shortcode:` whose code is known with its emoji.
///
/// Unknown codes, text inside `http://`, `https://` and `ftp://` URLs, and
/// colons that do not delimit a known code (such as the ones in `12:30:45`)
/// are copied through unchanged. Adjacent codes like `:fire::fire:` both
/// expand, because a closing colon can also open the next code.
pub fn replace_shortcodes(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    // Start of the input that has not been copied to `out` yet.
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if starts_with_scheme(&b[i..]) {
            // Skip the URL up to the next whitespace; it is copied verbatim later.
            i = b[i..]
                .iter()
                .position(|c| c.is_ascii_whitespace())
                .map_or(b.len(), |p| i + p);
            continue;
        }
        if let Some(j) = code_span_end(b, i) {
            match lookup(&text[i + 1..j]) {
                Some(emoji) => {
                    if last < i {
                        out.push_str(&text[last..i]);
                    }
                    out.push_str(emoji);
                    // The closing colon is consumed unless it opens the next code.
                    last = j + 1;
                    i = j;
                    continue;
                }
                // Unknown code: this colon is literal text, even if the previous
                // match had consumed it as its closing colon.
                None => last = last.min(i),
            }
        }
        i += 1;
    }
    out.push_str(&text[last..]);
    out
}

/// If `b[i]` is a colon opening a `:code:` span, returns the index of the closing colon.
fn code_span_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b':') {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && is_code_byte(b[j]) {
        j += 1;
    }
    (j > i + 1 && j < b.len() && b[j] == b':').then_some(j)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_unique() {
        for w in SHORTCODES.windows(2) {
            assert!(
                w[0].0 < w[1].0,
                "not strictly sorted: {:?} >= {:?}",
                w[0].0,
                w[1].0
            );
        }
        for &(code, emoji) in SHORTCODES {
            assert!(
                !code.is_empty() && !emoji.is_empty(),
                "empty entry {code:?}"
            );
            assert!(
                code.bytes().all(is_code_byte),
                "invalid shortcode characters: {code:?}"
            );
        }
    }

    #[test]
    fn lookup_basics() {
        assert_eq!(lookup("smile"), Some("\u{1F604}"));
        assert_eq!(lookup("SMILE"), Some("\u{1F604}"));
        assert_eq!(lookup("+1"), Some("\u{1F44D}"));
        assert_eq!(lookup("thumbsup"), Some("\u{1F44D}"));
        assert_eq!(lookup("fire"), Some("\u{1F525}"));
        assert_eq!(lookup("nope"), None);
        assert_eq!(lookup(""), None);
    }

    #[test]
    fn lookup_flags_and_keycaps() {
        assert_eq!(lookup("flag_se"), Some("\u{1F1F8}\u{1F1EA}"));
        assert_eq!(lookup("flag_us"), Some("\u{1F1FA}\u{1F1F8}"));
        assert_eq!(lookup("flag_gb"), Some("\u{1F1EC}\u{1F1E7}"));
        assert_eq!(lookup("flag_de"), Some("\u{1F1E9}\u{1F1EA}"));
        assert_eq!(lookup("one"), Some("1\u{FE0F}\u{20E3}"));
    }

    #[test]
    fn search_puts_names_that_start_with_it_first() {
        let names: Vec<_> = search("SMI").into_iter().map(|(k, _)| k).collect();
        let first_other = names.iter().position(|k| !k.starts_with("smi"));
        assert!(names[0].starts_with("smi") && names.contains(&"smile"));
        assert!(names[first_other.unwrap()..]
            .iter()
            .all(|k| !k.starts_with("smi") && k.contains("smi")));
        assert!(search("zzzz").is_empty());
    }

    #[test]
    fn names_being_typed() {
        assert_eq!(typed("hi :smi"), Some((3, "smi")));
        assert_eq!(typed("(:smi"), Some((1, "smi")));
        assert_eq!(typed("å😄:+1"), Some(("å😄".len(), "+1")));
        for t in [
            "",
            ":",
            ":D",
            ":p",
            "hi :smi le",
            "12:30",
            "http://a:smi",
            "std::smi",
            "a:smi",
        ] {
            assert_eq!(typed(t), None, "{t}");
        }
        assert_eq!(finished("hi :smile:"), Some((3, lookup("smile").unwrap())));
        assert_eq!(finished("😄:fire:").map(|f| f.0), Some(4));
        for t in [
            "::",
            ":nope:",
            "12:100:",
            "http://x/:fire:",
            ":smile",
            "a:fire:",
        ] {
            assert_eq!(finished(t), None, "{t}");
        }
    }

    #[test]
    fn complete_thu_includes_thumbsup() {
        let got = complete("thu");
        assert!(got.contains(&("thumbsup", "\u{1F44D}")));
        assert!(got.iter().all(|(k, _)| k.starts_with("thu")));
    }

    #[test]
    fn complete_is_sorted_capped_and_case_insensitive() {
        let got = complete("THU");
        assert_eq!(got, complete("thu"));
        assert!(got.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(complete("").len(), MAX_COMPLETIONS);
        assert!(complete("zzzz_no_such").is_empty());
    }

    #[test]
    fn replace_keeps_time_url_and_unknown_codes() {
        let input = "hi :smile: at 12:30:45 see https://x.com/:smile: :nope:";
        assert_eq!(
            replace_shortcodes(input),
            "hi \u{1F604} at 12:30:45 see https://x.com/:smile: :nope:"
        );
    }

    #[test]
    fn replace_leaves_ftp_and_http_urls_alone() {
        assert_eq!(
            replace_shortcodes("ftp://h/:fire: and http://h/:fire:!"),
            "ftp://h/:fire: and http://h/:fire:!"
        );
    }

    #[test]
    fn replace_adjacent_codes() {
        assert_eq!(replace_shortcodes(":fire::fire:"), "\u{1F525}\u{1F525}");
        assert_eq!(
            replace_shortcodes(":fire::nope::fire:"),
            "\u{1F525}:nope:\u{1F525}"
        );
        assert_eq!(replace_shortcodes(":fire:"), "\u{1F525}");
    }

    #[test]
    fn replace_plain_and_edge_text() {
        assert_eq!(replace_shortcodes("no codes here"), "no codes here");
        assert_eq!(replace_shortcodes("::"), "::");
        assert_eq!(replace_shortcodes(":fire"), ":fire");
        assert_eq!(
            replace_shortcodes("caf\u{E9} :FIRE: \u{1F600}"),
            "caf\u{E9} \u{1F525} \u{1F600}"
        );
        assert_eq!(replace_shortcodes("12:smile"), "12:smile");
    }

    #[test]
    fn zwj_sequences_round_trip() {
        let man_technologist = "\u{1F468}\u{200D}\u{1F4BB}";
        assert_eq!(lookup("man_technologist"), Some(man_technologist));
        assert_eq!(replace_shortcodes(":man_technologist:"), man_technologist);
        let rainbow = "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}";
        assert_eq!(
            replace_shortcodes("pride :rainbow_flag:"),
            format!("pride {rainbow}")
        );
        assert_eq!(
            replace_shortcodes("\u{1F468}\u{200D}\u{1F4BB}"),
            man_technologist
        );
    }
}
