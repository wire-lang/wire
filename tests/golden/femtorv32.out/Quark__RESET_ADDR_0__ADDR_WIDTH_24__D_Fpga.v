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
    wire [4:0] _t270 = instr[4:0];
    wire [6:0] _t272 = instr[29:23];
    wire [4:0] _t273 = instr[9:5];
    wire [11:0] _t274 = {_t272, _t273};
    wire [4:0] _t277 = instr[22:18];
    wire [11:0] _t278 = {_t272, _t277};
    wire [31:0] _t279 = {{20{_t278[11]}}, _t278};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] loadstore_offset = _t270[3] ? {{20{_t274[11]}}, _t274} : _t279;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] loadstore_addr = rs1[23:0] + loadstore_offset[23:0];
    wire [1:0] _t347 = loadstore_addr[1:0];
    wire _t356 = _t347[0];
    wire [7:0] _t357 = rs2[7:0];
    wire _t358 = _t347[1];
    wire [7:0] _t359 = rs2[15:8];
    wire [15:0] _t363 = {_t356 ? _t357 : _t358 ? _t359 : rs2[31:24], _t358 ? _t357 : rs2[23:16]};
    wire [23:0] _t364 = {_t363, _t356 ? _t357 : _t359};
    wire [31:0] _t366 = {_t364, _t357};
    wire [2:0] op = instr[12:10];
    wire [1:0] _t256 = op[1:0];
    wire [1:0] size = _t256 == 2'd0 ? 2'd0 : _t256 == 2'd1 ? 2'd1 : 2'd2;
    wire _t368 = size == 2'd0;
    wire _t372 = size == 2'd1;
    wire [35:0] lanes = {_t366, _t368 ? 4'd1 << _t347 : _t372 ? (_t358 ? 4'hc : 4'd3) : 4'hf};
    wire _t384 = _t15 == 4'd4;
    wire [3:0] _t58 = _t270 == 5'h18 ? 4'd9 : (_t270 & 5'd2) == 5'd2 ? 4'd5 : 4'ha;
    wire [3:0] _t59 = _t270 == 5'd5 ? 4'd8 : _t58;
    wire [3:0] _t60 = _t270 == 5'hd ? 4'd7 : _t59;
    wire [3:0] _t61 = _t270 == 5'h19 ? 4'd6 : _t60;
    wire [3:0] _t62 = _t270 == 5'h1c ? 4'd4 : _t61;
    wire [3:0] _t63 = _t270 == 5'hc ? 4'd3 : _t62;
    wire [3:0] _t64 = _t270 == 5'd8 ? 4'd2 : _t63;
    wire [3:0] _t65 = _t270 == 5'd4 ? 4'd1 : _t64;
    wire [3:0] \class = _t270 == 5'd0 ? 4'd0 : _t65;
    wire _t386 = \class == 4'd2;
    wire _t394 = \class == 4'd0;
    wire alu_busy = shamt != 5'd0;
    wire [3:0] _t22 = {{{reset, bus_rbusy}, bus_wbusy}, alu_busy};
    wire _t76 = \class == 4'd3;
    wire is_alu = (\class == 4'd1) | _t76;
    wire _t82 = op == 3'd1;
    wire is_shift = _t82 | (op == 3'd5);
    wire [4:0] _t89 = {_t22, _t394 | _t386 | (is_alu & is_shift)};
    wire write_back = (\class != 4'd9) & (\class != 4'd2) & (_t384 | (_t15 == 4'd8));
    wire [4:0] _t115 = instr[17:13];
    wire [31:0] _t120 = {{{_t278, _t115}, op}, 12'd0};
    wire _t131 = _t272[5];
    wire [31:0] alu_in1 = rs1;
    wire _t137 = \class == 4'd9;
    wire [31:0] alu_in2 = _t76 | _t137 ? rs2 : _t279;
    wire [32:0] _t147 = {1'b0, alu_in1} - {1'b0, alu_in2};
    wire [31:0] _t149 = _t147[31:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t151 = 32'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t154 = alu_in1[31];
    wire _t148 = _t147[32];
    wire [34:0] cmp = {{{_t149, _t149 == 32'd0}, _t154 != alu_in2[31] ? _t154 : _t148}, _t148};
    wire [31:0] alu_plus = alu_in1 + alu_in2;
    wire _t168 = cmp[1];
    wire _t172 = cmp[0];
    wire [31:0] _t184 = op == 3'd6 ? alu_in1 | alu_in2 : op == 3'd7 ? alu_in1 & alu_in2 : shifted;
    wire [31:0] _t185 = op == 3'd4 ? alu_in1 ^ alu_in2 : _t184;
    wire [31:0] _t186 = op == 3'd3 ? {31'd0, _t172} : _t185;
    wire [31:0] _t187 = op == 3'd2 ? {31'd0, _t168} : _t186;
    wire [31:0] alu_out = op == 3'd0 ? (_t76 & _t131 ? cmp[34:3] : alu_plus) : _t187;
    wire _t191 = \class == 4'd8;
    wire _t193 = \class == 4'd5;
    wire _t195 = _t272[6];
    wire [5:0] _t204 = _t272[5:0];
    wire [20:0] _t210 = {{{{{{_t195, _t115}, op}, _t277[0]}, _t204}, _t277[4:1]}, 1'b0};
    wire [12:0] _t235 = {{{{_t195, _t273[0]}, _t204}, _t273[4:1]}, 1'b0};
    wire [31:0] _t237 = _t191 ? _t120 : {{19{_t235[12]}}, _t235};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_offset = _t193 ? {{11{_t210[20]}}, _t210} : _t237;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] pc_plus_imm = pc + pc_offset[23:0];
    wire _t247 = \class == 4'd6;
    wire [23:0] pc_plus4 = pc + 24'd4;
    wire _t268 = op[2];
    wire [15:0] _t289 = _t358 ? bus_rdata[31:16] : bus_rdata[15:0];
    wire [7:0] _t293 = _t356 ? _t289[15:8] : _t289[7:0];
    wire [31:0] _t304 = _t372 ? (_t268 ? {16'd0, _t289} : {{16{_t289[15]}}, _t289}) : bus_rdata;
    wire [31:0] _t305 = _t368 ? (_t268 ? {24'd0, _t293} : {{24{_t293[7]}}, _t293}) : _t304;
    wire [31:0] _t307 = _t394 ? _t305 : 32'd0;
    wire [31:0] _t308 = _t193 | _t247 ? {8'd0, pc_plus4} : _t307;
    wire [31:0] _t309 = _t191 ? {8'd0, pc_plus_imm} : _t308;
    wire [31:0] _t310 = is_alu ? alu_out : _t309;
    wire [31:0] _t311 = \class == 4'd7 ? _t120 : _t310;
    wire [31:0] write_back_data = \class == 4'd4 ? cycles : _t311;
    wire alu_wr = _t384 & is_alu;
    wire _t320 = alu_wr & is_shift;
    wire [31:0] _t336 = _t82 ? shifted << 1 : {_t131 & shifted[31], shifted[31:1]};
    wire [31:0] _t337 = alu_busy ? _t336 : _t320 ? alu_in1 : shifted;
    wire _t399 = ~reset;
    wire _t404 = ~bus_rbusy;
    wire _t427 = cmp[2];
    wire _t449 = op == 3'd5 ? ~_t168 : op == 3'd6 ? _t172 : op == 3'd7 ? ~_t172 : 1'b0;
    wire _t450 = op == 3'd4 ? _t168 : _t449;
    wire _t451 = op == 3'd1 ? ~_t427 : _t450;
    wire _t452 = op == 3'd0 ? _t427 : _t451;
    wire _t453 = _t137 & _t452;
    wire jump = _t193 | _t453;
    wire [23:0] _t457 = _t247 ? {alu_plus[23:1], 1'b0} : jump ? pc_plus_imm : pc_plus4;
    wire [23:0] _t458 = _t384 ? _t457 : pc;
    wire [23:0] _t459 = _t342 ? pc : _t458;
    wire [23:0] _t463 = _t399 ? _t151[23:0] : _t459;
    always @(posedge clk) begin
        pc <= _t463;
        instr <= _t399 ? instr : _t342 ? (_t404 ? bus_rdata[31:2] : instr) : instr;
        rs1 <= _t399 ? rs1 : _t342 ? (_t404 ? register_file[bus_rdata[19:15]] : rs1) : rs1;
        rs2 <= _t399 ? rs2 : _t342 ? (_t404 ? register_file[bus_rdata[24:20]] : rs2) : rs2;
        shifted <= _t337;
        shamt <= alu_busy ? shamt - 5'd1 : _t320 ? alu_in2[4:0] : shamt;
        cycles <= cycles + 32'd1;
    end
    always @(posedge clk) begin
        if (write_back & (_t273 != 5'd0) ? 1'b1 : 1'b0) register_file[_t273] <= write_back_data;
    end
    Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga state_1 (.clk(clk), .x(_t89), .y(_t15));
    assign bus_addr = _t340 | _t342 ? {8'd0, pc} : {8'd0, loadstore_addr};
    assign bus_wdata = lanes[35:4];
    assign bus_wmask = _t384 & _t386 ? lanes[3:0] : 4'd0;
    assign bus_rstrb = (_t384 & _t394) | _t340;
endmodule
