// Quark::<0, 24, Fpga>  (src/root.wire)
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
    wire [3:0] state_1_y;
    wire bus_addr_t0 = state_1_y == State_FetchInstr;
    wire bus_addr_t1 = state_1_y == State_WaitInstr;
    wire [4:0] class_t0 = instr[4:0];
    wire [6:0] shifted_t1 = instr[29:23];
    wire [4:0] pc_offset_t11 = instr[9:5];
    wire [11:0] loadstore_offset_t0 = {shifted_t1, pc_offset_t11};
    wire [31:0] loadstore_offset_t1 = {{20{loadstore_offset_t0[11]}}, loadstore_offset_t0};
    wire [4:0] write_back_data_t3 = instr[22:18];
    wire [11:0] write_back_data_t4 = {shifted_t1, write_back_data_t3};
    wire [31:0] alu_in2_t0 = {{20{write_back_data_t4[11]}}, write_back_data_t4};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] loadstore_offset = class_t0[3] ? loadstore_offset_t1 : alu_in2_t0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] loadstore_addr = rs1[23:0] + loadstore_offset[23:0];
    wire [1:0] write_back_data_t17 = loadstore_addr[1:0];
    wire write_back_data_t18 = write_back_data_t17[0];
    wire [7:0] lanes_t0 = rs2[7:0];
    wire write_back_data_t19 = write_back_data_t17[1];
    wire [7:0] lanes_t1 = rs2[15:8];
    wire [7:0] lanes_t2 = write_back_data_t19 ? lanes_t1 : rs2[31:24];
    wire [7:0] lanes_t3 = write_back_data_t18 ? lanes_t0 : lanes_t2;
    wire [15:0] lanes_t4 = {lanes_t3, write_back_data_t19 ? lanes_t0 : rs2[23:16]};
    wire [23:0] lanes_t5 = {lanes_t4, write_back_data_t18 ? lanes_t0 : lanes_t1};
    wire [31:0] lanes_t6 = {lanes_t5, lanes_t0};
    wire [2:0] op = instr[12:10];
    wire [1:0] size_t0 = op[1:0];
    wire [1:0] size = size_t0 == 2'd0 ? Size_Byte : size_t0 == 2'd1 ? Size_Half : Size_Word;
    wire size_is_Byte = size == Size_Byte;
    wire size_is_Half = size == Size_Half;
    wire [3:0] lanes_t7 = size_is_Half ? (write_back_data_t19 ? 4'hc : 4'd3) : 4'hf;
    wire [3:0] lanes_t8 = size_is_Byte ? 4'd1 << write_back_data_t17 : lanes_t7;
    wire [35:0] lanes = {lanes_t6, lanes_t8};
    wire bus_wmask_t0 = state_1_y == State_Execute;
    reg [3:0] \class ;
    always @* begin
        case (class_t0)
            5'd0: \class = Class_Load;
            5'd4: \class = Class_AluImm;
            5'd8: \class = Class_Store;
            5'hc: \class = Class_AluReg;
            5'h1c: \class = Class_System;
            5'h19: \class = Class_Jalr;
            5'hd: \class = Class_Lui;
            5'd5: \class = Class_Auipc;
            5'h18: \class = Class_Branch;
            default: \class = (class_t0 & 5'd2) == 5'd2 ? Class_Jal : Class_Other;
        endcase
    end
    wire class_is_Store = \class == Class_Store;
    wire class_is_Load = \class == Class_Load;
    wire alu_busy = shamt != 5'd0;
    wire class_is_AluReg = \class == Class_AluReg;
    wire is_alu = (\class == Class_AluImm) | class_is_AluReg;
    wire op_is_Sll = op == AluOp_Sll;
    wire is_shift = op_is_Sll | (op == AluOp_Shr);
    wire state_1_t0 = class_is_Load | class_is_Store | (is_alu & is_shift);
    wire [4:0] state_1_t1 = {{{{reset, bus_rbusy}, bus_wbusy}, alu_busy}, state_1_t0};
    Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga state_1 (
        .clk(clk),
        .x(state_1_t1),
        .y(state_1_y)
    );
    wire write_back_t0 = (\class != Class_Branch) & (\class != Class_Store);
    wire write_back = write_back_t0 & (bus_wmask_t0 | (state_1_y == State_WaitAluOrMem));
    wire [4:0] write_back_data_t0 = instr[17:13];
    wire [31:0] write_back_data_t1 = {{{write_back_data_t4, write_back_data_t0}, op}, 12'd0};
    wire shifted_t0 = shifted_t1[5];
    wire [31:0] alu_in1 = rs1;
    wire class_is_Branch = \class == Class_Branch;
    wire [31:0] alu_in2 = class_is_AluReg | class_is_Branch ? rs2 : alu_in2_t0;
    wire [32:0] cmp_t0 = {1'b0, alu_in1} - {1'b0, alu_in2};
    wire [31:0] cmp_t2 = cmp_t0[31:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_t0 = 32'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire cmp_t3 = alu_in1[31];
    wire cmp_t1 = cmp_t0[32];
    wire [33:0] cmp_t4 = {{cmp_t2, cmp_t2 == 32'd0}, cmp_t3 != alu_in2[31] ? cmp_t3 : cmp_t1};
    wire [34:0] cmp = {cmp_t4, cmp_t1};
    wire [31:0] alu_plus = alu_in1 + alu_in2;
    wire alu_out_t0 = cmp[1];
    wire alu_out_t1 = cmp[0];
    reg [31:0] alu_out;
    always @* begin
        case (op)
            AluOp_Add: alu_out = class_is_AluReg & shifted_t0 ? cmp[34:3] : alu_plus;
            AluOp_Slt: alu_out = {31'd0, alu_out_t0};
            AluOp_Sltu: alu_out = {31'd0, alu_out_t1};
            AluOp_Xor: alu_out = alu_in1 ^ alu_in2;
            AluOp_Or: alu_out = alu_in1 | alu_in2;
            AluOp_And: alu_out = alu_in1 & alu_in2;
            default: alu_out = shifted;
        endcase
    end
    wire class_is_Jal = \class == Class_Jal;
    wire pc_offset_t0 = shifted_t1[6];
    wire [9:0] pc_offset_t1 = {{{pc_offset_t0, write_back_data_t0}, op}, write_back_data_t3[0]};
    wire [5:0] pc_offset_t2 = shifted_t1[5:0];
    wire [15:0] pc_offset_t3 = {pc_offset_t1, pc_offset_t2};
    wire [19:0] pc_offset_t4 = {pc_offset_t3, write_back_data_t3[4:1]};
    wire [20:0] pc_offset_t5 = {pc_offset_t4, 1'b0};
    wire [7:0] pc_offset_t6 = {{pc_offset_t0, pc_offset_t11[0]}, pc_offset_t2};
    wire [11:0] pc_offset_t7 = {pc_offset_t6, pc_offset_t11[4:1]};
    wire [12:0] pc_offset_t8 = {pc_offset_t7, 1'b0};
    wire [31:0] pc_offset_t9 = {{19{pc_offset_t8[12]}}, pc_offset_t8};
    wire [31:0] pc_offset_t10 = \class == Class_Auipc ? write_back_data_t1 : pc_offset_t9;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_offset = class_is_Jal ? {{11{pc_offset_t5[20]}}, pc_offset_t5} : pc_offset_t10;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] pc_plus_imm = pc + pc_offset[23:0];
    wire [23:0] pc_plus4 = pc + 24'd4;
    wire write_back_data_t2 = op[2];
    wire [15:0] write_back_data_t5 = write_back_data_t19 ? bus_rdata[31:16] : bus_rdata[15:0];
    wire [7:0] write_back_data_t6 = write_back_data_t5[15:8];
    wire [7:0] write_back_data_t7 = write_back_data_t5[7:0];
    wire [7:0] write_back_data_t8 = write_back_data_t18 ? write_back_data_t6 : write_back_data_t7;
    wire [31:0] write_back_data_t9 = {24'd0, write_back_data_t8};
    wire [31:0] write_back_data_t10 = {{24{write_back_data_t8[7]}}, write_back_data_t8};
    wire [31:0] write_back_data_t11 = write_back_data_t2 ? write_back_data_t9 : write_back_data_t10;
    wire [31:0] write_back_data_t12 = {16'd0, write_back_data_t5};
    wire [31:0] write_back_data_t13 = {{16{write_back_data_t5[15]}}, write_back_data_t5};
    wire [31:0] write_back_data_t14 = write_back_data_t2 ? write_back_data_t12 : write_back_data_t13;
    wire [31:0] write_back_data_t15 = size_is_Half ? write_back_data_t14 : bus_rdata;
    wire [31:0] write_back_data_t16 = size_is_Byte ? write_back_data_t11 : write_back_data_t15;
    reg [31:0] write_back_data;
    always @* begin
        case (\class )
            Class_System: write_back_data = cycles;
            Class_Lui: write_back_data = write_back_data_t1;
            Class_AluImm, Class_AluReg: write_back_data = alu_out;
            Class_Auipc: write_back_data = {8'd0, pc_plus_imm};
            Class_Jal, Class_Jalr: write_back_data = {8'd0, pc_plus4};
            Class_Load: write_back_data = write_back_data_t16;
            default: write_back_data = 32'd0;
        endcase
    end
    wire register_file_t0 = write_back & (pc_offset_t11 != 5'd0) ? 1'b1 : 1'b0;
    wire alu_wr = bus_wmask_t0 & is_alu;
    wire shifted_t2 = alu_wr & is_shift;
    wire [31:0] shifted_t3 = op_is_Sll ? shifted << 1 : {shifted_t0 & shifted[31], shifted[31:1]};
    wire [31:0] shifted_t4 = alu_busy ? shifted_t3 : shifted_t2 ? alu_in1 : shifted;
    wire pc_t1 = ~reset;
    wire instr_t0 = ~bus_rbusy;
    wire jump_t0 = cmp[2];
    reg jump_t1;
    always @* begin
        case (op)
            3'd0: jump_t1 = jump_t0;
            3'd1: jump_t1 = ~jump_t0;
            3'd4: jump_t1 = alu_out_t0;
            3'd5: jump_t1 = ~alu_out_t0;
            3'd6: jump_t1 = alu_out_t1;
            3'd7: jump_t1 = ~alu_out_t1;
            default: jump_t1 = 1'b0;
        endcase
    end
    wire jump = class_is_Jal | (class_is_Branch & jump_t1);
    wire [23:0] pc_t2 = jump ? pc_plus_imm : pc_plus4;
    wire [23:0] pc_t3 = \class == Class_Jalr ? {alu_plus[23:1], 1'b0} : pc_t2;
    wire [23:0] pc_t4 = bus_wmask_t0 ? pc_t3 : pc;
    wire [23:0] pc_t5 = bus_addr_t1 ? pc : pc_t4;
    wire [23:0] pc_t6 = pc_t1 ? pc_t0[23:0] : pc_t5;
    always @(posedge clk) begin
        pc <= pc_t6;
        instr <= pc_t1 ? instr : bus_addr_t1 ? (instr_t0 ? bus_rdata[31:2] : instr) : instr;
        rs1 <= pc_t1 ? rs1 : bus_addr_t1 ? (instr_t0 ? register_file[bus_rdata[19:15]] : rs1) : rs1;
        rs2 <= pc_t1 ? rs2 : bus_addr_t1 ? (instr_t0 ? register_file[bus_rdata[24:20]] : rs2) : rs2;
        shifted <= shifted_t4;
        shamt <= alu_busy ? shamt - 5'd1 : shifted_t2 ? alu_in2[4:0] : shamt;
        cycles <= cycles + 32'd1;
    end
    always @(posedge clk) begin
        if (register_file_t0) register_file[pc_offset_t11] <= write_back_data;
    end
    assign bus_addr = bus_addr_t0 | bus_addr_t1 ? {8'd0, pc} : {8'd0, loadstore_addr};
    assign bus_wdata = lanes[35:4];
    assign bus_wmask = bus_wmask_t0 & class_is_Store ? lanes[3:0] : 4'd0;
    assign bus_rstrb = (bus_wmask_t0 & class_is_Load) | bus_addr_t0;
endmodule
