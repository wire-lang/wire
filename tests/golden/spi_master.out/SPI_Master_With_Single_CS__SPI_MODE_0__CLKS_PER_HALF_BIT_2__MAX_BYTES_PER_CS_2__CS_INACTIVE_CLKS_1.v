`timescale 1ns / 1ns
module SPI_Master_With_Single_CS__SPI_MODE_0__CLKS_PER_HALF_BIT_2__MAX_BYTES_PER_CS_2__CS_INACTIVE_CLKS_1 (
    input wire i_Clk,
    input wire i_Rst_L,
    input wire [1:0] i_TX_Count,
    input wire [7:0] i_TX_Byte,
    input wire i_TX_DV,
    input wire i_SPI_MISO,
    output wire o_TX_Ready,
    output wire [1:0] o_RX_Count,
    output wire o_RX_DV,
    output wire [7:0] o_RX_Byte,
    output wire o_SPI_Clk,
    output wire o_SPI_MOSI,
    output wire o_SPI_CS_n
);
    /* verilator lint_off SYNCASYNCNET */
    localparam [1:0] State_Idle = 2'd0;
    localparam [1:0] State_Transfer = 2'd1;
    localparam [1:0] State_Inactive = 2'd2;
    reg [3:0] state;
    reg cs_n;
    reg [1:0] rx_count;
    wire [1:0] state_tag = state[3:2];
    wire state_is_Idle = state_tag == State_Idle;
    wire state_is_Transfer = state_tag == State_Transfer;
    wire master_o_TX_Ready;
    wire [1:0] o_TX_Ready_t0 = state[1:0];
    wire o_TX_Ready_t1 = o_TX_Ready_t0 != 2'd0;
    wire o_TX_Ready_t2 = state_is_Transfer ? master_o_TX_Ready & o_TX_Ready_t1 : 1'b0;
    wire o_TX_Ready_t3 = state_is_Idle ? 1'b1 : o_TX_Ready_t2;
    wire master_o_RX_DV;
    wire [7:0] master_o_RX_Byte;
    wire master_o_SPI_Clk;
    wire master_o_SPI_MOSI;
    wire [3:0] state_t0 = i_TX_DV ? {State_Transfer, i_TX_Count - 2'd1} : state;
    wire [1:0] state_t1 = o_TX_Ready_t0 - 2'd1;
    wire [3:0] state_t2 = i_TX_DV ? {State_Transfer, state_t1} : state;
    wire [3:0] state_t3 = o_TX_Ready_t1 ? state_t2 : {State_Inactive, 2'd1};
    wire cs_n_t0 = master_o_TX_Ready ? (o_TX_Ready_t1 ? cs_n : 1'b1) : cs_n;
    wire [3:0] state_t4 = master_o_TX_Ready ? state_t3 : state;
    wire [3:0] state_t5 = o_TX_Ready_t1 ? {State_Inactive, state_t1} : {State_Idle, 2'd0};
    wire cs_n_t1 = state_is_Transfer ? cs_n_t0 : cs_n;
    wire [3:0] state_t6 = state_is_Transfer ? state_t4 : state_t5;
    wire cs_n_t2 = state_is_Idle ? (i_TX_DV ? 1'b0 : cs_n) : cs_n_t1;
    wire [3:0] state_t7 = state_is_Idle ? state_t0 : state_t6;
    always @(posedge i_Clk or negedge i_Rst_L) begin
        if (!i_Rst_L) begin
            state <= 4'd0;
            cs_n <= 1'b1;
        end else begin
            state <= state_t7;
            cs_n <= cs_n_t2;
        end
    end
    always @(posedge i_Clk) begin
        rx_count <= cs_n ? 2'd0 : master_o_RX_DV ? rx_count + 2'd1 : rx_count;
    end
    SPI_Master__SPI_MODE_0__CLKS_PER_HALF_BIT_2 master (.i_Clk(i_Clk), .i_Rst_L(i_Rst_L), .i_TX_Byte(i_TX_Byte), .i_TX_DV(i_TX_DV), .i_SPI_MISO(i_SPI_MISO), .o_TX_Ready(master_o_TX_Ready), .o_RX_DV(master_o_RX_DV), .o_RX_Byte(master_o_RX_Byte), .o_SPI_Clk(master_o_SPI_Clk), .o_SPI_MOSI(master_o_SPI_MOSI));
    assign o_TX_Ready = ~i_TX_DV & o_TX_Ready_t3;
    assign o_RX_Count = rx_count;
    assign o_RX_DV = master_o_RX_DV;
    assign o_RX_Byte = master_o_RX_Byte;
    assign o_SPI_Clk = master_o_SPI_Clk;
    assign o_SPI_MOSI = master_o_SPI_MOSI;
    assign o_SPI_CS_n = cs_n;
    /* verilator lint_on SYNCASYNCNET */
endmodule
