// FemtoRV32::<0, 24, Fpga>  (src/root.wire)
`timescale 1ns / 1ns
module FemtoRV32 (
    input wire clk,
    input wire reset,
    input wire [31:0] mem_rdata,
    input wire mem_rbusy,
    input wire mem_wbusy,
    output wire [31:0] mem_addr,
    output wire [31:0] mem_wdata,
    output wire [3:0] mem_wmask,
    output wire mem_rstrb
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
    wire mem_addr_t0 = state_1_y == State_FetchInstr;
    wire mem_addr_t1 = state_1_y == State_WaitInstr;
    wire [4:0] instr_opcode = instr[4:0];
    wire [6:0] instr_funct7 = instr[29:23];
    wire [4:0] instr_rd = instr[9:5];
    wire [11:0] loadstore_offset_t0 = {instr_funct7, instr_rd};
    wire [31:0] loadstore_offset_t1 = {{20{loadstore_offset_t0[11]}}, loadstore_offset_t0};
    wire [4:0] instr_rs2 = instr[22:18];
    wire [11:0] write_back_data_t2 = {instr_funct7, instr_rs2};
    wire [31:0] alu_in2_t0 = {{20{write_back_data_t2[11]}}, write_back_data_t2};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] loadstore_offset = instr_opcode[3] ? loadstore_offset_t1 : alu_in2_t0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] loadstore_addr = rs1[23:0] + loadstore_offset[23:0];
    wire [1:0] write_back_data_t15 = loadstore_addr[1:0];
    wire write_back_data_t16 = write_back_data_t15[0];
    wire [7:0] lanes_t0 = rs2[7:0];
    wire write_back_data_t17 = write_back_data_t15[1];
    wire [7:0] lanes_t1 = rs2[15:8];
    wire [7:0] lanes_t2 = write_back_data_t17 ? lanes_t1 : rs2[31:24];
    wire [7:0] lanes_t3 = write_back_data_t16 ? lanes_t0 : lanes_t2;
    wire [15:0] lanes_t4 = {lanes_t3, write_back_data_t17 ? lanes_t0 : rs2[23:16]};
    wire [23:0] lanes_t5 = {lanes_t4, write_back_data_t16 ? lanes_t0 : lanes_t1};
    wire [31:0] lanes_t6 = {lanes_t5, lanes_t0};
    wire [2:0] op = instr[12:10];
    wire [1:0] size_t0 = op[1:0];
    wire [1:0] size = size_t0 == 2'd0 ? Size_Byte : size_t0 == 2'd1 ? Size_Half : Size_Word;
    wire size_is_Byte = size == Size_Byte;
    wire size_is_Half = size == Size_Half;
    wire [3:0] lanes_t7 = size_is_Half ? (write_back_data_t17 ? 4'hc : 4'd3) : 4'hf;
    wire [3:0] lanes_t8 = size_is_Byte ? 4'd1 << write_back_data_t15 : lanes_t7;
    wire [35:0] lanes = {lanes_t6, lanes_t8};
    wire mem_wmask_t0 = state_1_y == State_Execute;
    reg [3:0] \class ;
    always @* begin
        case (instr_opcode)
            5'd0: \class = Class_Load;
            5'd4: \class = Class_AluImm;
            5'd8: \class = Class_Store;
            5'hc: \class = Class_AluReg;
            5'h1c: \class = Class_System;
            5'h19: \class = Class_Jalr;
            5'hd: \class = Class_Lui;
            5'd5: \class = Class_Auipc;
            5'h18: \class = Class_Branch;
            default: \class = (instr_opcode & 5'd2) == 5'd2 ? Class_Jal : Class_Other;
        endcase
    end
    wire class_is_Store = \class == Class_Store;
    wire [3:0] lanes_mask = lanes[3:0];
    wire class_is_Load = \class == Class_Load;
    wire alu_busy = shamt != 5'd0;
    wire class_is_AluReg = \class == Class_AluReg;
    wire is_alu = (\class == Class_AluImm) | class_is_AluReg;
    wire op_is_Sll = op == AluOp_Sll;
    wire is_shift = op_is_Sll | (op == AluOp_Shr);
    wire state_1_t0 = class_is_Load | class_is_Store | (is_alu & is_shift);
    wire [4:0] state_1_t1 = {{{{reset, mem_rbusy}, mem_wbusy}, alu_busy}, state_1_t0};
    Moore state_1 (.clk(clk), .x(state_1_t1), .y(state_1_y));
    wire write_back_t0 = (\class != Class_Branch) & (\class != Class_Store);
    wire write_back = write_back_t0 & (mem_wmask_t0 | (state_1_y == State_WaitAluOrMem));
    wire [4:0] instr_rs1 = instr[17:13];
    wire [31:0] write_back_data_t0 = {{{write_back_data_t2, instr_rs1}, op}, 12'd0};
    wire shifted_t0 = instr_funct7[5];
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
    wire [31:0] cmp_diff = cmp[34:3];
    wire [31:0] alu_plus = alu_in1 + alu_in2;
    wire cmp_lt = cmp[1];
    wire cmp_ltu = cmp[0];
    reg [31:0] alu_out;
    always @* begin
        case (op)
            AluOp_Add: alu_out = class_is_AluReg & shifted_t0 ? cmp_diff : alu_plus;
            AluOp_Slt: alu_out = {31'd0, cmp_lt};
            AluOp_Sltu: alu_out = {31'd0, cmp_ltu};
            AluOp_Xor: alu_out = alu_in1 ^ alu_in2;
            AluOp_Or: alu_out = alu_in1 | alu_in2;
            AluOp_And: alu_out = alu_in1 & alu_in2;
            default: alu_out = shifted;
        endcase
    end
    wire class_is_Jal = \class == Class_Jal;
    wire pc_offset_t0 = instr_funct7[6];
    wire [5:0] pc_offset_t1 = instr_funct7[5:0];
    wire [15:0] pc_offset_t2 = {{{{pc_offset_t0, instr_rs1}, op}, instr_rs2[0]}, pc_offset_t1};
    wire [19:0] pc_offset_t3 = {pc_offset_t2, instr_rs2[4:1]};
    wire [20:0] pc_offset_t4 = {pc_offset_t3, 1'b0};
    wire [12:0] pc_offset_t5 = {{{{pc_offset_t0, instr_rd[0]}, pc_offset_t1}, instr_rd[4:1]}, 1'b0};
    wire [31:0] pc_offset_t6 = {{19{pc_offset_t5[12]}}, pc_offset_t5};
    wire [31:0] pc_offset_t7 = \class == Class_Auipc ? write_back_data_t0 : pc_offset_t6;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] pc_offset = class_is_Jal ? {{11{pc_offset_t4[20]}}, pc_offset_t4} : pc_offset_t7;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [23:0] pc_plus_imm = pc + pc_offset[23:0];
    wire [23:0] pc_plus4 = pc + 24'd4;
    wire write_back_data_t1 = op[2];
    wire [15:0] write_back_data_t3 = write_back_data_t17 ? mem_rdata[31:16] : mem_rdata[15:0];
    wire [7:0] write_back_data_t4 = write_back_data_t3[15:8];
    wire [7:0] write_back_data_t5 = write_back_data_t3[7:0];
    wire [7:0] write_back_data_t6 = write_back_data_t16 ? write_back_data_t4 : write_back_data_t5;
    wire [31:0] write_back_data_t7 = {24'd0, write_back_data_t6};
    wire [31:0] write_back_data_t8 = {{24{write_back_data_t6[7]}}, write_back_data_t6};
    wire [31:0] write_back_data_t9 = write_back_data_t1 ? write_back_data_t7 : write_back_data_t8;
    wire [31:0] write_back_data_t10 = {16'd0, write_back_data_t3};
    wire [31:0] write_back_data_t11 = {{16{write_back_data_t3[15]}}, write_back_data_t3};
    wire [31:0] write_back_data_t12 = write_back_data_t1 ? write_back_data_t10 : write_back_data_t11;
    wire [31:0] write_back_data_t13 = size_is_Half ? write_back_data_t12 : mem_rdata;
    wire [31:0] write_back_data_t14 = size_is_Byte ? write_back_data_t9 : write_back_data_t13;
    reg [31:0] write_back_data;
    always @* begin
        case (\class )
            Class_System: write_back_data = cycles;
            Class_Lui: write_back_data = write_back_data_t0;
            Class_AluImm, Class_AluReg: write_back_data = alu_out;
            Class_Auipc: write_back_data = {8'd0, pc_plus_imm};
            Class_Jal, Class_Jalr: write_back_data = {8'd0, pc_plus4};
            Class_Load: write_back_data = write_back_data_t14;
            default: write_back_data = 32'd0;
        endcase
    end
    wire register_file_t0 = write_back & (instr_rd != 5'd0) ? 1'b1 : 1'b0;
    wire alu_wr = mem_wmask_t0 & is_alu;
    wire shifted_t1 = alu_wr & is_shift;
    wire [31:0] shifted_t2 = op_is_Sll ? shifted << 1 : {shifted_t0 & shifted[31], shifted[31:1]};
    wire [31:0] shifted_t3 = alu_busy ? shifted_t2 : shifted_t1 ? alu_in1 : shifted;
    wire pc_t1 = ~reset;
    wire instr_t0 = ~mem_rbusy;
    wire cmp_eq = cmp[2];
    reg jump_t0;
    always @* begin
        case (op)
            3'd0: jump_t0 = cmp_eq;
            3'd1: jump_t0 = ~cmp_eq;
            3'd4: jump_t0 = cmp_lt;
            3'd5: jump_t0 = ~cmp_lt;
            3'd6: jump_t0 = cmp_ltu;
            3'd7: jump_t0 = ~cmp_ltu;
            default: jump_t0 = 1'b0;
        endcase
    end
    wire jump = class_is_Jal | (class_is_Branch & jump_t0);
    wire [23:0] pc_t2 = jump ? pc_plus_imm : pc_plus4;
    wire [23:0] pc_t3 = \class == Class_Jalr ? {alu_plus[23:1], 1'b0} : pc_t2;
    wire [23:0] pc_t4 = mem_wmask_t0 ? pc_t3 : pc;
    wire [23:0] pc_t5 = mem_addr_t1 ? pc : pc_t4;
    wire [23:0] pc_t6 = pc_t1 ? pc_t0[23:0] : pc_t5;
    always @(posedge clk) begin
        pc <= pc_t6;
        instr <= pc_t1 ? instr : mem_addr_t1 ? (instr_t0 ? mem_rdata[31:2] : instr) : instr;
        rs1 <= pc_t1 ? rs1 : mem_addr_t1 ? (instr_t0 ? register_file[mem_rdata[19:15]] : rs1) : rs1;
        rs2 <= pc_t1 ? rs2 : mem_addr_t1 ? (instr_t0 ? register_file[mem_rdata[24:20]] : rs2) : rs2;
        shifted <= shifted_t3;
        shamt <= alu_busy ? shamt - 5'd1 : shifted_t1 ? alu_in2[4:0] : shamt;
        cycles <= cycles + 32'd1;
    end
    always @(posedge clk) begin
        if (register_file_t0) register_file[instr_rd] <= write_back_data;
    end
    assign mem_addr = mem_addr_t0 | mem_addr_t1 ? {8'd0, pc} : {8'd0, loadstore_addr};
    assign mem_wdata = lanes[35:4];
    assign mem_wmask = mem_wmask_t0 & class_is_Store ? lanes_mask : 4'd0;
    assign mem_rstrb = (mem_wmask_t0 & class_is_Load) | mem_addr_t0;
endmodule
