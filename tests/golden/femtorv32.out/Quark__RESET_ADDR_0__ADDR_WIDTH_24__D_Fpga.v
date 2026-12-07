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
    localparam [3:0] Class_Load = 4'd0;
    localparam [3:0] Class_AluImm = 4'd1;
    localparam [3:0] Class_Store = 4'd2;
    localparam [3:0] Class_AluReg = 4'd3;
    localparam [3:0] Class_System = 4'd4;
    localparam [3:0] Class_Jal = 4'd5;
    localparam [3:0] Class_Jalr = 4'd6;
    localparam [3:0] Class_Lui = 4'd7;
    localparam [3:0] Class_Auipc = 4'd8;
    localparam [3:0] Class_Branch = 4'd9;
    localparam [3:0] Class_Other = 4'ha;
    localparam [2:0] AluOp_Add = 3'd0;
    localparam [2:0] AluOp_Sll = 3'd1;
    localparam [2:0] AluOp_Slt = 3'd2;
    localparam [2:0] AluOp_Sltu = 3'd3;
    localparam [2:0] AluOp_Xor = 3'd4;
    localparam [2:0] AluOp_Shr = 3'd5;
    localparam [2:0] AluOp_Or = 3'd6;
    localparam [2:0] AluOp_And = 3'd7;
    localparam [3:0] State_FetchInstr = 4'd1;
    localparam [3:0] State_WaitInstr = 4'd2;
    localparam [3:0] State_Execute = 4'd4;
    localparam [3:0] State_WaitAluOrMem = 4'd8;
    localparam [1:0] Size_Byte = 2'd0;
    localparam [1:0] Size_Half = 2'd1;
    localparam [1:0] Size_Word = 2'd2;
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
    wire _t340 = _t15 == State_FetchInstr;
    wire _t342 = _t15 == State_WaitInstr;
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
    wire [1:0] size = _t256 == 2'd0 ? Size_Byte : _t256 == 2'd1 ? Size_Half : Size_Word;
    wire size_is_Byte = size == Size_Byte;
    wire size_is_Half = size == Size_Half;
    wire [3:0] _t379 = size_is_Byte ? 4'd1 << _t347 : size_is_Half ? (_t358 ? 4'hc : 4'd3) : 4'hf;
    wire [35:0] lanes = {_t366, _t379};
    wire _t384 = _t15 == State_Execute;
    reg [3:0] \class ;
    always @* begin
        case (_t270)
            5'd0: \class = Class_Load;
            5'd4: \class = Class_AluImm;
            5'd8: \class = Class_Store;
            5'hc: \class = Class_AluReg;
            5'h1c: \class = Class_System;
            5'h19: \class = Class_Jalr;
            5'hd: \class = Class_Lui;
            5'd5: \class = Class_Auipc;
            5'h18: \class = Class_Branch;
            default: \class = (_t270 & 5'd2) == 5'd2 ? Class_Jal : Class_Other;
        endcase
    end
    wire class_is_Store = \class == Class_Store;
    wire class_is_Load = \class == Class_Load;
    wire alu_busy = shamt != 5'd0;
    wire class_is_AluReg = \class == Class_AluReg;
    wire is_alu = (\class == Class_AluImm) | class_is_AluReg;
    wire op_is_Sll = op == AluOp_Sll;
    wire is_shift = op_is_Sll | (op == AluOp_Shr);
    wire _t88 = class_is_Load | class_is_Store | (is_alu & is_shift);
    wire [4:0] _t89 = {{{{reset, bus_rbusy}, bus_wbusy}, alu_busy}, _t88};
    wire _t94 = (\class != Class_Branch) & (\class != Class_Store);
    wire write_back = _t94 & (_t384 | (_t15 == State_WaitAluOrMem));
    wire [4:0] _t115 = instr[17:13];
    wire [31:0] _t120 = {{{_t278, _t115}, op}, 12'd0};
    wire _t131 = _t272[5];
    wire [31:0] alu_in1 = rs1;
    wire class_is_Branch = \class == Class_Branch;
    wire [31:0] alu_in2 = class_is_AluReg | class_is_Branch ? rs2 : _t279;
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
    reg [31:0] alu_out;
    always @* begin
        case (op)
            AluOp_Add: alu_out = class_is_AluReg & _t131 ? cmp[34:3] : alu_plus;
            AluOp_Slt: alu_out = {31'd0, _t168};
            AluOp_Sltu: alu_out = {31'd0, _t172};
            AluOp_Xor: alu_out = alu_in1 ^ alu_in2;
            AluOp_Or: alu_out = alu_in1 | alu_in2;
            AluOp_And: alu_out = alu_in1 & alu_in2;
            default: alu_out = shifted;
        endcase
    end
    wire class_is_Jal = \class == Class_Jal;
    wire _t195 = _t272[6];
    wire [5:0] _t204 = _t272[5:0];
    wire [20:0] _t210 = {{{{{{_t195, _t115}, op}, _t277[0]}, _t204}, _t277[4:1]}, 1'b0};
    wire [12:0] _t235 = {{{{_t195, _t273[0]}, _t204}, _t273[4:1]}, 1'b0};
    wire [31:0] _t237 = \class == Class_Auipc ? _t120 : {{19{_t235[12]}}, _t235};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_offset = class_is_Jal ? {{11{_t210[20]}}, _t210} : _t237;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] pc_plus_imm = pc + pc_offset[23:0];
    wire [23:0] pc_plus4 = pc + 24'd4;
    wire _t268 = op[2];
    wire [15:0] _t289 = _t358 ? bus_rdata[31:16] : bus_rdata[15:0];
    wire [7:0] _t293 = _t356 ? _t289[15:8] : _t289[7:0];
    wire [31:0] _t303 = _t268 ? {16'd0, _t289} : {{16{_t289[15]}}, _t289};
    wire [31:0] _t304 = size_is_Half ? _t303 : bus_rdata;
    wire [31:0] _t305 = size_is_Byte ? (_t268 ? {24'd0, _t293} : {{24{_t293[7]}}, _t293}) : _t304;
    reg [31:0] write_back_data;
    always @* begin
        case (\class )
            Class_System: write_back_data = cycles;
            Class_Lui: write_back_data = _t120;
            Class_AluImm, Class_AluReg: write_back_data = alu_out;
            Class_Auipc: write_back_data = {8'd0, pc_plus_imm};
            Class_Jal, Class_Jalr: write_back_data = {8'd0, pc_plus4};
            Class_Load: write_back_data = _t305;
            default: write_back_data = 32'd0;
        endcase
    end
    wire alu_wr = _t384 & is_alu;
    wire _t320 = alu_wr & is_shift;
    wire [31:0] _t336 = op_is_Sll ? shifted << 1 : {_t131 & shifted[31], shifted[31:1]};
    wire [31:0] _t337 = alu_busy ? _t336 : _t320 ? alu_in1 : shifted;
    wire _t399 = ~reset;
    wire _t404 = ~bus_rbusy;
    wire _t427 = cmp[2];
    reg _t452;
    always @* begin
        case (op)
            3'd0: _t452 = _t427;
            3'd1: _t452 = ~_t427;
            3'd4: _t452 = _t168;
            3'd5: _t452 = ~_t168;
            3'd6: _t452 = _t172;
            3'd7: _t452 = ~_t172;
            default: _t452 = 1'b0;
        endcase
    end
    wire jump = class_is_Jal | (class_is_Branch & _t452);
    wire [23:0] _t456 = jump ? pc_plus_imm : pc_plus4;
    wire [23:0] _t457 = \class == Class_Jalr ? {alu_plus[23:1], 1'b0} : _t456;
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
    assign bus_wmask = _t384 & class_is_Store ? lanes[3:0] : 4'd0;
    assign bus_rstrb = (_t384 & class_is_Load) | _t340;
endmodule
