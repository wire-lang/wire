// uart::<8>  (src/root.wire)
`timescale 1ns / 1ns
module uart (
    input wire clk,
    input wire rst,
    input wire [7:0] s_axis_tdata,
    input wire s_axis_tvalid,
    input wire m_axis_tready,
    input wire rxd,
    input wire [15:0] prescale,
    output wire s_axis_tready,
    output wire [7:0] m_axis_tdata,
    output wire m_axis_tvalid,
    output wire txd,
    output wire tx_busy,
    output wire rx_busy,
    output wire rx_overrun_error,
    output wire rx_frame_error
);
    wire rx_dst_valid;
    wire [7:0] rx_dst_data;
    wire rx_busy_1;
    wire rx_overrun_error_1;
    wire rx_frame_error_1;
    UartRx__W_8 rx (
        .clk(clk),
        .rst(rst),
        .rxd(rxd),
        .prescale(prescale),
        .dst_ready(m_axis_tready),
        .dst_valid(rx_dst_valid),
        .dst_data(rx_dst_data),
        .busy(rx_busy_1),
        .overrun_error(rx_overrun_error_1),
        .frame_error(rx_frame_error_1)
    );
    wire tx_src_ready;
    wire s_axis_ready;
    wire s_axis_dst_valid;
    wire [7:0] s_axis_dst_data;
    AsStream__T_u8 s_axis (
        .data(s_axis_tdata),
        .valid(s_axis_tvalid),
        .dst_ready(tx_src_ready),
        .ready(s_axis_ready),
        .dst_valid(s_axis_dst_valid),
        .dst_data(s_axis_dst_data)
    );
    wire tx_txd;
    wire tx_busy_1;
    UartTx__W_8 tx (
        .clk(clk),
        .rst(rst),
        .src_valid(s_axis_dst_valid),
        .src_data(s_axis_dst_data),
        .prescale(prescale),
        .src_ready(tx_src_ready),
        .txd(tx_txd),
        .busy(tx_busy_1)
    );
    assign s_axis_tready = s_axis_ready;
    assign m_axis_tdata = rx_dst_data;
    assign m_axis_tvalid = rx_dst_valid;
    assign txd = tx_txd;
    assign tx_busy = tx_busy_1;
    assign rx_busy = rx_busy_1;
    assign rx_overrun_error = rx_overrun_error_1;
    assign rx_frame_error = rx_frame_error_1;
endmodule
