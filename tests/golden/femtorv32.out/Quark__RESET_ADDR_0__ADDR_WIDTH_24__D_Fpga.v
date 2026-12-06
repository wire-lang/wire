`timescale 1ns / 1ns
module Quark__RESET_ADDR_0__ADDR_WIDTH_24__D_Fpga (
    input wire clk,
    input wire reset,
    input wire [31:0] bus_rdata,
    input wire bus_rbusy,
    input wire bus_wbusy,
    output wire [31:0] bus_addr,
    output wire [31:0] bus_wdata,
    output wire [3:0] bus_wmask,
    output wire bus_rstrb
);
    reg [31:0] register_file [0:31];
    initial begin
        register_file[0] = 32'd0;
    end
    reg [23:0] pc;
    reg [29:0] instr;
    reg [31:0] rs1;
    reg [31:0] rs2;
    reg [31:0] shifted;
    reg [4:0] shamt;
    initial shamt = 5'd0;
    reg [31:0] cycles;
    initial cycles = 32'd0;
    wire [3:0] _t15;
    wire _t340 = _t15 == 4'd1;
    wire _t342 = _t15 == 4'd2;
    wire _t343 = _t340 | _t342;
    wire [31:0] _t344 = {8'd0, pc};
    wire [23:0] _t269 = rs1[23:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [4:0] _t270 = instr[4:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t271 = _t270[3];
    wire [6:0] _t272 = instr[29:23];
    wire [4:0] _t273 = instr[9:5];
    wire [11:0] _t274 = {_t272, _t273};
    wire [31:0] _t275 = {{20{_t274[11]}}, _t274};
    wire [6:0] _t276 = instr[29:23];
    wire [4:0] _t277 = instr[22:18];
    wire [11:0] _t278 = {_t276, _t277};
    wire [31:0] _t279 = {{20{_t278[11]}}, _t278};
    wire [31:0] _t280 = _t271 ? _t275 : _t279;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] loadstore_offset = _t280;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] _t282 = loadstore_offset[23:0];
    wire [23:0] _t283 = _t269 + _t282;
    wire [23:0] loadstore_addr = _t283;
    wire [31:0] _t345 = {8'd0, loadstore_addr};
    wire [31:0] _t346 = _t343 ? _t344 : _t345;
    wire [31:0] _t4 = _t346;
    wire [1:0] _t347 = loadstore_addr[1:0];
    wire _t356 = _t347[0];
    wire [7:0] _t357 = rs2[7:0];
    wire _t358 = _t347[1];
    wire [7:0] _t359 = rs2[15:8];
    wire [7:0] _t360 = rs2[31:24];
    wire [7:0] _t361 = _t358 ? _t359 : _t360;
    wire [7:0] _t362 = _t356 ? _t357 : _t361;
    wire _t352 = _t347[1];
    wire [7:0] _t353 = rs2[7:0];
    wire [7:0] _t354 = rs2[23:16];
    wire [7:0] _t355 = _t352 ? _t353 : _t354;
    wire [15:0] _t363 = {_t362, _t355};
    wire _t348 = _t347[0];
    wire [7:0] _t349 = rs2[7:0];
    wire [7:0] _t350 = rs2[15:8];
    wire [7:0] _t351 = _t348 ? _t349 : _t350;
    wire [23:0] _t364 = {_t363, _t351};
    wire [7:0] _t365 = rs2[7:0];
    wire [31:0] _t366 = {_t364, _t365};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t255 = instr[12:10];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t256 = _t255[1:0];
    wire _t258 = _t256 == 2'd0;
    wire _t261 = _t256 == 2'd1;
    wire [1:0] _t264 = _t261 ? 2'd1 : 2'd2;
    wire [1:0] _t265 = _t258 ? 2'd0 : _t264;
    wire [1:0] size = _t265;
    wire _t368 = size == 2'd0;
    wire [3:0] _t370 = 4'd1 << _t347;
    wire _t372 = size == 2'd1;
    wire _t373 = _t347[1];
    wire [3:0] _t376 = _t373 ? 4'd12 : 4'd3;
    wire [3:0] _t378 = _t372 ? _t376 : 4'd15;
    wire [3:0] _t379 = _t368 ? _t370 : _t378;
    wire [35:0] _t380 = {_t366, _t379};
    wire [35:0] lanes = _t380;
    wire [31:0] _t382 = lanes[35:4];
    wire [31:0] _t5 = _t382;
    wire _t384 = _t15 == 4'd4;
    wire [4:0] _t23 = instr[4:0];
    wire _t25 = _t23 == 5'd0;
    wire _t28 = _t23 == 5'd4;
    wire _t31 = _t23 == 5'd8;
    wire _t34 = _t23 == 5'd12;
    wire _t37 = _t23 == 5'd28;
    wire _t40 = _t23 == 5'd25;
    wire _t43 = _t23 == 5'd13;
    wire _t46 = _t23 == 5'd5;
    wire _t49 = _t23 == 5'd24;
    wire [4:0] _t52 = _t23 & 5'd2;
    wire _t54 = _t52 == 5'd2;
    wire [3:0] _t57 = _t54 ? 4'd5 : 4'd10;
    wire [3:0] _t58 = _t49 ? 4'd9 : _t57;
    wire [3:0] _t59 = _t46 ? 4'd8 : _t58;
    wire [3:0] _t60 = _t43 ? 4'd7 : _t59;
    wire [3:0] _t61 = _t40 ? 4'd6 : _t60;
    wire [3:0] _t62 = _t37 ? 4'd4 : _t61;
    wire [3:0] _t63 = _t34 ? 4'd3 : _t62;
    wire [3:0] _t64 = _t31 ? 4'd2 : _t63;
    wire [3:0] _t65 = _t28 ? 4'd1 : _t64;
    wire [3:0] _t66 = _t25 ? 4'd0 : _t65;
    wire [3:0] \class = _t66;
    wire _t386 = \class == 4'd2;
    wire _t387 = _t384 & _t386;
    wire [3:0] _t388 = lanes[3:0];
    wire [3:0] _t390 = _t387 ? _t388 : 4'd0;
    wire [3:0] _t6 = _t390;
    wire _t392 = _t15 == 4'd4;
    wire _t394 = \class == 4'd0;
    wire _t395 = _t392 & _t394;
    wire _t397 = _t15 == 4'd1;
    wire _t398 = _t395 | _t397;
    wire _t7 = _t398;
    wire [1:0] _t17 = {reset, bus_rbusy};
    wire [2:0] _t18 = {_t17, bus_wbusy};
    wire _t20 = shamt != 5'd0;
    wire alu_busy = _t20;
    wire [3:0] _t22 = {_t18, alu_busy};
    wire _t69 = \class == 4'd0;
    wire _t71 = \class == 4'd2;
    wire _t72 = _t69 | _t71;
    wire _t74 = \class == 4'd1;
    wire _t76 = \class == 4'd3;
    wire _t77 = _t74 | _t76;
    wire is_alu = _t77;
    wire [2:0] _t79 = instr[12:10];
    wire [2:0] op = _t79;
    wire _t82 = op == 3'd1;
    wire _t84 = op == 3'd5;
    wire _t85 = _t82 | _t84;
    wire is_shift = _t85;
    wire _t87 = is_alu & is_shift;
    wire _t88 = _t72 | _t87;
    wire [4:0] _t89 = {_t22, _t88};
    wire [4:0] _t14 = _t89;
    wire _t91 = \class != 4'd9;
    wire _t93 = \class != 4'd2;
    wire _t94 = _t91 & _t93;
    wire _t96 = _t15 == 4'd4;
    wire _t98 = _t15 == 4'd8;
    wire _t99 = _t96 | _t98;
    wire _t100 = _t94 & _t99;
    wire write_back = _t100;
    wire [4:0] _t102 = instr[9:5];
    wire _t104 = _t102 != 5'd0;
    wire _t105 = write_back & _t104;
    wire [4:0] _t106 = instr[9:5];
    wire _t109 = \class == 4'd4;
    wire _t111 = \class == 4'd7;
    wire [6:0] _t112 = instr[29:23];
    wire [4:0] _t113 = instr[22:18];
    wire [11:0] _t114 = {_t112, _t113};
    wire [4:0] _t115 = instr[17:13];
    wire [16:0] _t116 = {_t114, _t115};
    wire [2:0] _t117 = instr[12:10];
    wire [19:0] _t118 = {_t116, _t117};
    wire [31:0] _t120 = {_t118, 12'd0};
    wire _t122 = \class == 4'd1;
    wire _t124 = \class == 4'd3;
    wire _t125 = _t122 | _t124;
    wire _t127 = op == 3'd0;
    wire _t129 = \class == 4'd3;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t130 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t131 = _t130[5];
    wire _t132 = _t129 & _t131;
    wire [31:0] alu_in1 = rs1;
    wire [32:0] _t145 = {1'd0, alu_in1};
    wire _t135 = \class == 4'd3;
    wire _t137 = \class == 4'd9;
    wire _t138 = _t135 | _t137;
    wire [6:0] _t139 = instr[29:23];
    wire [4:0] _t140 = instr[22:18];
    wire [11:0] _t141 = {_t139, _t140};
    wire [31:0] _t142 = {{20{_t141[11]}}, _t141};
    wire [31:0] _t143 = _t138 ? rs2 : _t142;
    wire [31:0] alu_in2 = _t143;
    wire [32:0] _t146 = {1'd0, alu_in2};
    wire [32:0] _t147 = _t145 - _t146;
    wire [31:0] _t149 = _t147[31:0];
    wire [31:0] _t150 = _t147[31:0];
    wire _t152 = _t150 == 32'd0;
    wire [32:0] _t153 = {_t149, _t152};
    wire _t154 = alu_in1[31];
    wire _t155 = alu_in2[31];
    wire _t156 = _t154 != _t155;
    wire _t157 = alu_in1[31];
    wire _t148 = _t147[32];
    wire _t158 = _t156 ? _t157 : _t148;
    wire [33:0] _t159 = {_t153, _t158};
    wire [34:0] _t160 = {_t159, _t148};
    wire [34:0] cmp = _t160;
    wire [31:0] _t162 = cmp[34:3];
    wire [31:0] _t163 = alu_in1 + alu_in2;
    wire [31:0] alu_plus = _t163;
    wire [31:0] _t165 = _t132 ? _t162 : alu_plus;
    wire _t167 = op == 3'd2;
    wire _t168 = cmp[1];
    wire [31:0] _t169 = {31'd0, _t168};
    wire _t171 = op == 3'd3;
    wire _t172 = cmp[0];
    wire [31:0] _t173 = {31'd0, _t172};
    wire _t175 = op == 3'd4;
    wire [31:0] _t176 = alu_in1 ^ alu_in2;
    wire _t178 = op == 3'd6;
    wire [31:0] _t179 = alu_in1 | alu_in2;
    wire _t181 = op == 3'd7;
    wire [31:0] _t182 = alu_in1 & alu_in2;
    wire [31:0] _t183 = _t181 ? _t182 : shifted;
    wire [31:0] _t184 = _t178 ? _t179 : _t183;
    wire [31:0] _t185 = _t175 ? _t176 : _t184;
    wire [31:0] _t186 = _t171 ? _t173 : _t185;
    wire [31:0] _t187 = _t167 ? _t169 : _t186;
    wire [31:0] _t188 = _t127 ? _t165 : _t187;
    wire [31:0] alu_out = _t188;
    wire _t191 = \class == 4'd8;
    wire _t193 = \class == 4'd5;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t194 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t195 = _t194[6];
    wire [4:0] _t196 = instr[17:13];
    wire [5:0] _t197 = {_t195, _t196};
    wire [2:0] _t198 = instr[12:10];
    wire [8:0] _t199 = {_t197, _t198};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [4:0] _t200 = instr[22:18];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t201 = _t200[0];
    wire [9:0] _t202 = {_t199, _t201};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t203 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [5:0] _t204 = _t203[5:0];
    wire [15:0] _t205 = {_t202, _t204};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [4:0] _t206 = instr[22:18];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t207 = _t206[4:1];
    wire [19:0] _t208 = {_t205, _t207};
    wire [20:0] _t210 = {_t208, 1'd0};
    wire [31:0] _t211 = {{11{_t210[20]}}, _t210};
    wire _t213 = \class == 4'd8;
    wire [6:0] _t214 = instr[29:23];
    wire [4:0] _t215 = instr[22:18];
    wire [11:0] _t216 = {_t214, _t215};
    wire [4:0] _t217 = instr[17:13];
    wire [16:0] _t218 = {_t216, _t217};
    wire [2:0] _t219 = instr[12:10];
    wire [19:0] _t220 = {_t218, _t219};
    wire [31:0] _t222 = {_t220, 12'd0};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t223 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t224 = _t223[6];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [4:0] _t225 = instr[9:5];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t226 = _t225[0];
    wire [1:0] _t227 = {_t224, _t226};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t228 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [5:0] _t229 = _t228[5:0];
    wire [7:0] _t230 = {_t227, _t229};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [4:0] _t231 = instr[9:5];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t232 = _t231[4:1];
    wire [11:0] _t233 = {_t230, _t232};
    wire [12:0] _t235 = {_t233, 1'd0};
    wire [31:0] _t236 = {{19{_t235[12]}}, _t235};
    wire [31:0] _t237 = _t213 ? _t222 : _t236;
    wire [31:0] _t238 = _t193 ? _t211 : _t237;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_offset = _t238;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] _t240 = pc_offset[23:0];
    wire [23:0] _t241 = pc + _t240;
    wire [23:0] pc_plus_imm = _t241;
    wire [31:0] _t243 = {8'd0, pc_plus_imm};
    wire _t245 = \class == 4'd5;
    wire _t247 = \class == 4'd6;
    wire _t248 = _t245 | _t247;
    wire [23:0] _t250 = pc + 24'd4;
    wire [23:0] pc_plus4 = _t250;
    wire [31:0] _t252 = {8'd0, pc_plus4};
    wire _t254 = \class == 4'd0;
    wire _t295 = size == 2'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t267 = instr[12:10];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t268 = _t267[2];
    wire [1:0] _t285 = loadstore_addr[1:0];
    wire _t290 = _t285[0];
    wire _t286 = _t285[1];
    wire [15:0] _t287 = bus_rdata[31:16];
    wire [15:0] _t288 = bus_rdata[15:0];
    wire [15:0] _t289 = _t286 ? _t287 : _t288;
    wire [7:0] _t291 = _t289[15:8];
    wire [7:0] _t292 = _t289[7:0];
    wire [7:0] _t293 = _t290 ? _t291 : _t292;
    wire [31:0] _t296 = {24'd0, _t293};
    wire [31:0] _t297 = {{24{_t293[7]}}, _t293};
    wire [31:0] _t298 = _t268 ? _t296 : _t297;
    wire _t300 = size == 2'd1;
    wire [31:0] _t301 = {16'd0, _t289};
    wire [31:0] _t302 = {{16{_t289[15]}}, _t289};
    wire [31:0] _t303 = _t268 ? _t301 : _t302;
    wire [31:0] _t304 = _t300 ? _t303 : bus_rdata;
    wire [31:0] _t305 = _t295 ? _t298 : _t304;
    wire [31:0] _t307 = _t254 ? _t305 : 32'd0;
    wire [31:0] _t308 = _t248 ? _t252 : _t307;
    wire [31:0] _t309 = _t191 ? _t243 : _t308;
    wire [31:0] _t310 = _t125 ? alu_out : _t309;
    wire [31:0] _t311 = _t111 ? _t120 : _t310;
    wire [31:0] _t312 = _t109 ? cycles : _t311;
    wire [31:0] write_back_data = _t312;
    wire _t315 = _t105 ? 1'd1 : 1'd0;
    wire _t317 = _t15 == 4'd4;
    wire _t318 = _t317 & is_alu;
    wire alu_wr = _t318;
    wire _t320 = alu_wr & is_shift;
    wire [4:0] _t321 = alu_in2[4:0];
    wire [31:0] _t322 = _t320 ? alu_in1 : shifted;
    wire [4:0] _t323 = _t320 ? _t321 : shamt;
    wire [4:0] _t325 = shamt - 5'd1;
    wire _t327 = op == 3'd1;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [6:0] _t328 = instr[29:23];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t329 = _t328[5];
    wire [31:0] _t331 = shifted << 1'd1;
    wire _t332 = shifted[31];
    wire _t333 = _t329 & _t332;
    wire [30:0] _t334 = shifted[31:1];
    wire [31:0] _t335 = {_t333, _t334};
    wire [31:0] _t336 = _t327 ? _t331 : _t335;
    wire [31:0] _t337 = alu_busy ? _t336 : _t322;
    wire [4:0] _t338 = alu_busy ? _t325 : _t323;
    wire _t399 = ~reset;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t400 = 32'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] _t401 = _t400[23:0];
    wire _t403 = _t15 == 4'd2;
    wire _t404 = ~bus_rbusy;
    wire [4:0] _t405 = bus_rdata[19:15];
    wire [31:0] _t406 = register_file[_t405];
    wire [4:0] _t407 = bus_rdata[24:20];
    wire [31:0] _t408 = register_file[_t407];
    wire [29:0] _t409 = bus_rdata[31:2];
    wire [31:0] _t410 = _t404 ? _t406 : rs1;
    wire [31:0] _t411 = _t404 ? _t408 : rs2;
    wire [29:0] _t412 = _t404 ? _t409 : instr;
    wire _t414 = _t15 == 4'd4;
    wire _t416 = \class == 4'd6;
    wire [22:0] _t417 = alu_plus[23:1];
    wire [23:0] _t419 = {_t417, 1'd0};
    wire _t421 = \class == 4'd5;
    wire _t423 = \class == 4'd9;
    wire [2:0] _t424 = instr[12:10];
    wire _t426 = _t424 == 3'd0;
    wire _t427 = cmp[2];
    wire _t429 = _t424 == 3'd1;
    wire _t430 = cmp[2];
    wire _t431 = ~_t430;
    wire _t433 = _t424 == 3'd4;
    wire _t434 = cmp[1];
    wire _t436 = _t424 == 3'd5;
    wire _t437 = cmp[1];
    wire _t438 = ~_t437;
    wire _t440 = _t424 == 3'd6;
    wire _t441 = cmp[0];
    wire _t443 = _t424 == 3'd7;
    wire _t444 = cmp[0];
    wire _t445 = ~_t444;
    wire _t447 = _t443 ? _t445 : 1'd0;
    wire _t448 = _t440 ? _t441 : _t447;
    wire _t449 = _t436 ? _t438 : _t448;
    wire _t450 = _t433 ? _t434 : _t449;
    wire _t451 = _t429 ? _t431 : _t450;
    wire _t452 = _t426 ? _t427 : _t451;
    wire _t453 = _t423 & _t452;
    wire _t454 = _t421 | _t453;
    wire jump = _t454;
    wire [23:0] _t456 = jump ? pc_plus_imm : pc_plus4;
    wire [23:0] _t457 = _t416 ? _t419 : _t456;
    wire [23:0] _t458 = _t414 ? _t457 : pc;
    wire [23:0] _t459 = _t403 ? pc : _t458;
    wire [31:0] _t460 = _t403 ? _t410 : rs1;
    wire [31:0] _t461 = _t403 ? _t411 : rs2;
    wire [29:0] _t462 = _t403 ? _t412 : instr;
    wire [23:0] _t463 = _t399 ? _t401 : _t459;
    wire [31:0] _t464 = _t399 ? rs1 : _t460;
    wire [31:0] _t465 = _t399 ? rs2 : _t461;
    wire [29:0] _t466 = _t399 ? instr : _t462;
    wire [31:0] _t468 = cycles + 32'd1;
    always @(posedge clk) begin
        pc <= _t463;
        instr <= _t466;
        rs1 <= _t464;
        rs2 <= _t465;
        shifted <= _t337;
        shamt <= _t338;
        cycles <= _t468;
    end
    always @(posedge clk) begin
        if (_t315) register_file[_t106] <= write_back_data;
    end
    Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga state_1 (.clk(clk), .x(_t14), .y(_t15));
    assign bus_addr = _t4;
    assign bus_wdata = _t5;
    assign bus_wmask = _t6;
    assign bus_rstrb = _t7;
endmodule
